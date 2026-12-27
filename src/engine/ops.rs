use std::cell::RefCell;
use std::collections::HashMap;

use rayon::prelude::*;

use super::{AlphaState, Image};
use crate::model::param::MaskPoint;

const EPS: f32 = 1e-7;

pub fn luma(p: [f32; 4]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let d = e1 - e0;
    let t = if d.abs() < EPS {
        if x >= e1 {
            1.0
        } else {
            0.0
        }
    } else {
        ((x - e0) / d).clamp(0.0, 1.0)
    };
    t * t * (3.0 - 2.0 * t)
}

pub fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

/// Un-premultiply, run `f` on straight RGBA, re-premultiply.
pub fn straight<F: Fn([f32; 4]) -> [f32; 4]>(p: [f32; 4], f: F) -> [f32; 4] {
    let a = p[3];
    if a <= EPS {
        return [0.0, 0.0, 0.0, 0.0];
    }
    // Opaque pixels are already straight: skip the divide and re-multiply.
    // This is the common case for graded plates and saves two divisions and
    // three multiplies per channel pass.
    if a == 1.0 {
        let s = f(p);
        let sa = s[3];
        return if sa == 1.0 {
            s
        } else {
            [s[0] * sa, s[1] * sa, s[2] * sa, sa]
        };
    }
    let s = f([p[0] / a, p[1] / a, p[2] / a, a]);
    [s[0] * s[3], s[1] * s[3], s[2] * s[3], s[3]]
}

pub fn rgb_to_hsv(r: f32, g: f32, b: f32) -> [f32; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d.abs() < EPS {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) * 60.0
    } else if max == g {
        ((b - r) / d + 2.0) * 60.0
    } else {
        ((r - g) / d + 4.0) * 60.0
    };
    let s = if max.abs() < EPS { 0.0 } else { d / max };
    [h, s, max]
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let (r, g, b) = match h as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

// ---------------------------------------------------------------------------
// Blur
// ---------------------------------------------------------------------------

fn box_h(src: &Image, r: i32) -> Image {
    if r <= 0 {
        return src.clone();
    }
    let w = src.w;
    let h = src.h;
    let win = (2 * r + 1) as f32;
    let mut out = Image::new(w, h);
    out.px
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            let y = y as isize;
            let mut acc = [0.0f32; 4];
            for x in -r..=r {
                let p = src.get_clamped(x as isize, y);
                for c in 0..4 {
                    acc[c] += p[c];
                }
            }
            for x in 0..w as i32 {
                row[x as usize] = [
                    acc[0] / win,
                    acc[1] / win,
                    acc[2] / win,
                    acc[3] / win,
                ];
                let add = src.get_clamped((x + r + 1) as isize, y);
                let sub = src.get_clamped((x - r) as isize, y);
                for c in 0..4 {
                    acc[c] += add[c] - sub[c];
                }
            }
        });
    out
}

fn transpose(src: &Image) -> Image {
    let w = src.w;
    let h = src.h;
    let mut out = Image::new(h, w);
    out.px
        .par_chunks_mut(h)
        .enumerate()
        .for_each(|(x, col)| {
            for y in 0..h {
                col[y] = src.px[y * w + x];
            }
        });
    out
}

pub fn blur(img: &Image, radius: f32, passes: usize) -> Image {
    let r = radius.round() as i32;
    if r <= 0 {
        return img.clone();
    }
    let mut a = img.clone();
    for _ in 0..passes.max(1) {
        a = box_h(&a, r);
        a = transpose(&a);
        a = box_h(&a, r);
        a = transpose(&a);
    }
    a
}

/// Horizontal box filter whose window radius can differ for every pixel. The
/// row is summed through a prefix table, so cost stays linear in width even
/// for large blur radii. Out-of-frame reads clamp to the edge exactly as
/// `box_h` does.
fn variable_box_h(src: &Image, radii: &[i32]) -> Image {
    let w = src.w;
    let h = src.h;
    let mut out = Image::new(w, h);
    out.px
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            let mut prefix: Vec<[f32; 4]> = Vec::with_capacity(w + 1);
            prefix.push([0.0; 4]);
            for x in 0..w {
                let p = src.px[y * w + x];
                let prev = prefix[x];
                prefix.push([
                    prev[0] + p[0],
                    prev[1] + p[1],
                    prev[2] + p[2],
                    prev[3] + p[3],
                ]);
            }
            for x in 0..w {
                let r = radii[y * w + x].max(0) as usize;
                let lo = x.saturating_sub(r);
                let hi = (x + r).min(w - 1);
                let a = prefix[lo];
                let b = prefix[hi + 1];
                let mut sum = [b[0] - a[0], b[1] - a[1], b[2] - a[2], b[3] - a[3]];
                let left = r.saturating_sub(x);
                let right = (x + r).saturating_sub(w - 1);
                if left > 0 {
                    let edge = src.px[y * w];
                    for c in 0..4 {
                        sum[c] += left as f32 * edge[c];
                    }
                }
                if right > 0 {
                    let edge = src.px[y * w + w - 1];
                    for c in 0..4 {
                        sum[c] += right as f32 * edge[c];
                    }
                }
                let inv = 1.0 / (2 * r + 1) as f32;
                row[x] = [sum[0] * inv, sum[1] * inv, sum[2] * inv, sum[3] * inv];
            }
        });
    out
}

fn transpose_radii(src: &[i32], w: usize, h: usize) -> Vec<i32> {
    let mut out = vec![0_i32; w * h];
    for y in 0..h {
        for x in 0..w {
            out[x * h + y] = src[y * w + x];
        }
    }
    out
}

fn blur_variable(img: &Image, radii: &[i32], passes: usize) -> Image {
    let transposed_radii = transpose_radii(radii, img.w, img.h);
    let mut current = img.clone();
    for _ in 0..passes.max(1) {
        let horizontal = variable_box_h(&current, radii);
        let vertical = variable_box_h(&transpose(&horizontal), &transposed_radii);
        current = transpose(&vertical);
    }
    current
}

pub fn sharpen(img: &Image, amount: f32, radius: f32) -> Image {
    if amount <= 0.0 {
        return img.clone();
    }
    let b = blur(img, radius, 2);
    let mut out = Image::new(img.w, img.h);
    for i in 0..img.px.len() {
        let p = img.px[i];
        let q = b.px[i];
        out.px[i] = [
            p[0] + (p[0] - q[0]) * amount,
            p[1] + (p[1] - q[1]) * amount,
            p[2] + (p[2] - q[2]) * amount,
            p[3] + (p[3] - q[3]) * amount,
        ];
    }
    out
}

/// Blender compositor Normalize, adapted to Noda's RGBA buffers.
///
/// Blender finds the minimum and maximum of a scalar Value socket and maps the
/// result to 0..1. Depth values can be near-infinite, so only samples inside
/// `[-range, range]` take part in the reduction; out-of-range samples clamp to
/// 0 or 1. Noda has no scalar sockets, so `channel` selects the RGBA component
/// or a named Z/depth sidecar channel. The result is written as greyscale RGB
/// and keeps the source alpha so it can still be composited.
pub fn normalize_depth(img: &Image, channel: usize, range: f32) -> Image {
    let limit = range.max(1e-6);
    let mut lo = limit;
    let mut hi = -limit;
    for y in 0..img.h {
        for x in 0..img.w {
            let v = depth_value(img, channel, x, y);
            if v.is_finite() && v >= -limit && v <= limit {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
    }
    // Nothing inside the range: behave like Blender's bounded reduction and
    // let values below/above the range land on the clamped ends.
    if lo > hi {
        lo = -limit;
        hi = limit;
    }
    let scale = if (hi - lo).abs() > EPS {
        1.0 / (hi - lo)
    } else {
        0.0
    };
    let mut out = Image::new(img.w, img.h);
    for y in 0..img.h {
        for x in 0..img.w {
            let index = y * img.w + x;
            let v = depth_value(img, channel, x, y);
            let n = ((v - lo) * scale).clamp(0.0, 1.0);
            let alpha = img.px[index][3];
            out.px[index] = [n, n, n, alpha];
        }
    }
    out
}

pub fn glow(img: &Image, threshold: f32, radius: f32, gain: f32) -> Image {
    let mut bright = Image::new(img.w, img.h);
    for i in 0..img.px.len() {
        let p = img.px[i];
        let l = luma(p);
        let k = ((l - threshold) / (1.0 - threshold).max(EPS)).max(0.0);
        bright.px[i] = [p[0] * k, p[1] * k, p[2] * k, p[3] * k];
    }
    let b = blur(&bright, radius, 3);
    let mut out = Image::new(img.w, img.h);
    for i in 0..img.px.len() {
        let p = img.px[i];
        let q = b.px[i];
        out.px[i] = [
            p[0] + q[0] * gain,
            p[1] + q[1] * gain,
            p[2] + q[2] * gain,
            p[3] + q[3] * gain,
        ];
    }
    out
}

// ---------------------------------------------------------------------------
// Compositing
// ---------------------------------------------------------------------------

/// Merge two premultiplied images. Modes 0-4 are Porter-Duff operators;
/// 5-17 are separable blend modes using the W3C compositing formula.
/// Over and Plus keep scene-linear RGB unclamped to alpha so HDR highlights
/// and additive emission survive; Minus and modes 7-17 still use their
/// bounded formulas.
pub fn merge(fg: &Image, bg: &Image, opacity: f32, mode: usize) -> Image {
    // Porter-Duff and separable blend maths only make sense with associated
    // alpha. Straight inputs are converted at the boundary, Natron-style;
    // already-premultiplied plates are borrowed so a full-frame Merge does not
    // clone both inputs just to read them.
    let fg_converted;
    let fg = if fg.alpha_state == AlphaState::Straight {
        fg_converted = fg.as_premultiplied();
        &fg_converted
    } else {
        fg
    };
    let bg_converted;
    let bg = if bg.alpha_state == AlphaState::Straight {
        bg_converted = bg.as_premultiplied();
        &bg_converted
    } else {
        bg
    };
    let w = bg.w;
    let h = bg.h;
    let mut out = Image::new(w, h);
    out.px
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w {
                let b = bg.px[y * w + x];
                let raw = fg.get_transparent(x as isize, y as isize);
                let f = [
                    raw[0] * opacity,
                    raw[1] * opacity,
                    raw[2] * opacity,
                    raw[3] * opacity,
                ];
                row[x] = merge_pixel(f, b, mode);
            }
        });
    out
}

fn merge_pixel(f: [f32; 4], b: [f32; 4], mode: usize) -> [f32; 4] {
    let fa = f[3].clamp(0.0, 1.0);
    let ba = b[3].clamp(0.0, 1.0);
    let over_alpha = fa + ba * (1.0 - fa);

    match mode {
        1 => [
            f[0] * ba,
            f[1] * ba,
            f[2] * ba,
            fa * ba,
        ], // In
        2 => [
            f[0] * (1.0 - ba),
            f[1] * (1.0 - ba),
            f[2] * (1.0 - ba),
            fa * (1.0 - ba),
        ], // Out
        3 => [
            f[0] * ba + b[0] * (1.0 - fa),
            f[1] * ba + b[1] * (1.0 - fa),
            f[2] * ba + b[2] * (1.0 - fa),
            ba,
        ], // Atop
        4 => [
            f[0] * (1.0 - ba) + b[0] * (1.0 - fa),
            f[1] * (1.0 - ba) + b[1] * (1.0 - fa),
            f[2] * (1.0 - ba) + b[2] * (1.0 - fa),
            fa * (1.0 - ba) + ba * (1.0 - fa),
        ], // Xor
        5 => {
            let a = (fa + ba).min(1.0);
            [
                f[0] + b[0],
                f[1] + b[1],
                f[2] + b[2],
                a,
            ]
        } // Plus
        6 => [
            (b[0] - f[0]).max(0.0),
            (b[1] - f[1]).max(0.0),
            (b[2] - f[2]).max(0.0),
            ba,
        ], // Minus
        _ => blend_separable(f, b, fa, ba, over_alpha, mode),
    }
}

fn blend_separable(
    f: [f32; 4],
    b: [f32; 4],
    fa: f32,
    ba: f32,
    ao: f32,
    mode: usize,
) -> [f32; 4] {
    if mode == 0 {
        return [
            f[0] + b[0] * (1.0 - fa),
            f[1] + b[1] * (1.0 - fa),
            f[2] + b[2] * (1.0 - fa),
            ao,
        ];
    }
    let cs = [
        if fa > EPS { (f[0] / fa).clamp(0.0, 1.0) } else { 0.0 },
        if fa > EPS { (f[1] / fa).clamp(0.0, 1.0) } else { 0.0 },
        if fa > EPS { (f[2] / fa).clamp(0.0, 1.0) } else { 0.0 },
    ];
    let cb = [
        if ba > EPS { (b[0] / ba).clamp(0.0, 1.0) } else { 0.0 },
        if ba > EPS { (b[1] / ba).clamp(0.0, 1.0) } else { 0.0 },
        if ba > EPS { (b[2] / ba).clamp(0.0, 1.0) } else { 0.0 },
    ];
    let bm = blend_rgb(cb, cs, mode);
    let mut out = [0.0f32; 4];
    for c in 0..3 {
        let v = cs[c] * (1.0 - ba) * fa + cb[c] * (1.0 - fa) * ba + bm[c] * fa * ba;
        out[c] = v.clamp(0.0, ao.max(0.0));
    }
    out[3] = ao;
    out
}

fn blend_rgb(cb: [f32; 3], cs: [f32; 3], mode: usize) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for c in 0..3 {
        out[c] = match mode {
            7 => cb[c] * cs[c],                                  // Multiply
            8 => cb[c] + cs[c] - cb[c] * cs[c],                   // Screen
            9 => {
                if cb[c] <= 0.5 {
                    2.0 * cb[c] * cs[c]
                } else {
                    1.0 - 2.0 * (1.0 - cb[c]) * (1.0 - cs[c])
                }
            } // Overlay
            10 => cb[c].min(cs[c]),                               // Darken
            11 => cb[c].max(cs[c]),                               // Lighten
            12 => (cb[c] - cs[c]).abs(),                          // Difference
            13 => cb[c] + cs[c] - 2.0 * cb[c] * cs[c],            // Exclusion
            14 => {
                if cs[c] <= 0.5 {
                    2.0 * cb[c] * cs[c]
                } else {
                    1.0 - 2.0 * (1.0 - cb[c]) * (1.0 - cs[c])
                }
            } // Hard Light
            15 => soft_light(cb[c], cs[c]),                       // Soft Light
            16 => {
                if cs[c] >= 1.0 {
                    1.0
                } else if cs[c] <= 0.0 {
                    0.0
                } else {
                    (cb[c] / (1.0 - cs[c])).min(1.0)
                }
            } // Color Dodge
            17 => {
                if cb[c] >= 1.0 {
                    1.0
                } else if cs[c] <= 0.0 {
                    0.0
                } else {
                    (1.0 - ((1.0 - cb[c]) / cs[c]).min(1.0)).max(0.0)
                }
            } // Color Burn
            _ => cb[c],
        };
    }
    out
}

fn soft_light(cb: f32, cs: f32) -> f32 {
    if cs <= 0.5 {
        cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
    } else {
        let d = if cb <= 0.25 {
            ((16.0 * cb - 12.0) * cb + 4.0) * cb
        } else {
            cb.sqrt()
        };
        cb + (2.0 * cs - 1.0) * (d - cb)
    }
}

pub fn mix(a: &Image, b: &Image, t: f32) -> Image {
    // Mixing stored pixels is only defined when both sides share an alpha
    // convention. Keep Noda's compositing convention at this boundary without
    // cloning inputs that already use it.
    let a_converted;
    let a = if a.alpha_state == AlphaState::Straight {
        a_converted = a.as_premultiplied();
        &a_converted
    } else {
        a
    };
    let b_converted;
    let b = if b.alpha_state == AlphaState::Straight {
        b_converted = b.as_premultiplied();
        &b_converted
    } else {
        b
    };
    let mut out = Image::new(a.w, a.h);
    for i in 0..out.px.len() {
        let pa = a.px[i];
        let pb = b.get_transparent(
            (i % a.w) as isize,
            (i / a.w) as isize,
        );
        out.px[i] = lerp4(pa, pb, t);
    }
    out
}

pub fn key_mix(a: &Image, b: &Image, matte: &Image, t: f32) -> Image {
    let a_converted;
    let a = if a.alpha_state == AlphaState::Straight {
        a_converted = a.as_premultiplied();
        &a_converted
    } else {
        a
    };
    let b_converted;
    let b = if b.alpha_state == AlphaState::Straight {
        b_converted = b.as_premultiplied();
        &b_converted
    } else {
        b
    };
    let mut out = Image::new(a.w, a.h);
    for i in 0..out.px.len() {
        let x = (i % a.w) as isize;
        let y = (i / a.w) as isize;
        // Inputs may have different resolutions (for example a still loaded
        // through FileIn versus a project-format image). Sample defensively.
        let pb = b.get_transparent(x, y);
        let pm = matte.get_transparent(x, y);
        let k = pm[3].clamp(0.0, 1.0) * t;
        out.px[i] = lerp4(pb, a.px[i], k);
    }
    out
}

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

pub fn luma_key(img: &Image, low: f32, high: f32, invert: bool, premult: bool) -> Image {
    let mut out = img.clone();
    // A keyer defines its own alpha convention: it replaces the alpha with a
    // matte. Leaving the primary input's state here made an Opaque plate stay
    // Opaque, so the Viewer and writers ignored the matte entirely.
    out.alpha_state = if premult {
        AlphaState::Premultiplied
    } else {
        AlphaState::Straight
    };
    for p in &mut out.px {
        let l = luma(*p);
        let mut a = smoothstep(low.min(high), low.max(high), l);
        if invert {
            a = 1.0 - a;
        }
        if premult {
            let old = p[3];
            let k = if old > EPS { a / old } else { 0.0 };
            p[0] *= k;
            p[1] *= k;
            p[2] *= k;
            p[3] = a;
        } else {
            p[3] = a;
        }
    }
    out
}

/// Chroma key: compare chromaticity (RGB with Rec. 709 luminance removed) so
/// lighting and neutral colours on the subject are not mistaken for the key.
/// The result is always premultiplied: the RGB is scaled by the foreground
/// matte and the matte becomes alpha.
pub fn chroma_key(img: &Image, key: [f32; 4], tol: f32, soft: f32, spill: f32) -> Image {
    // Work from straight colour so Premultiplied, Straight and Opaque inputs
    // all measure the same RGB values.
    let src = img.as_straight();
    let mut out = Image::new(img.w, img.h);
    out.alpha_state = AlphaState::Premultiplied;
    let k = [key[0], key[1], key[2]];
    let kl = luma([k[0], k[1], k[2], 1.0]);
    let kc = [k[0] - kl, k[1] - kl, k[2] - kl];
    // Despill the key's dominant channel: green for a green screen, blue for
    // a blue screen, etc.
    let dom = if k[1] >= k[0] && k[1] >= k[2] {
        1
    } else if k[2] >= k[0] {
        2
    } else {
        0
    };
    let (o1, o2) = match dom {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let soft = soft.max(0.001);
    let spill = spill.clamp(0.0, 1.0);
    out.px
        .par_iter_mut()
        .zip(src.px.par_iter())
        .for_each(|(dst, p)| {
            if p[3] <= EPS {
                *dst = [0.0, 0.0, 0.0, 0.0];
                return;
            }
            let mut s = [p[0], p[1], p[2]];
            let l = luma([s[0], s[1], s[2], 1.0]);
            let d = ((s[0] - l - kc[0]).powi(2)
                + (s[1] - l - kc[1]).powi(2)
                + (s[2] - l - kc[2]).powi(2))
            .sqrt();
            let a = smoothstep(tol, tol + soft, d);
            if spill > 0.0 {
                let m = s[dom] - s[o1].max(s[o2]);
                if m > 0.0 {
                    s[dom] -= m * spill;
                }
            }
            *dst = [s[0] * a, s[1] * a, s[2] * a, a];
        });
    out
}

pub fn diff_key(a: &Image, b: &Image, gain: f32, invert: bool, premult: bool) -> Image {
    let mut out = a.clone();
    out.alpha_state = if premult {
        AlphaState::Premultiplied
    } else {
        AlphaState::Straight
    };
    for i in 0..out.px.len() {
        let x = (i % a.w) as isize;
        let y = (i / a.w) as isize;
        let pa = a.px[i];
        let pb = b.get_transparent(x, y);
        let d = ((pa[0] - pb[0]).abs() + (pa[1] - pb[1]).abs() + (pa[2] - pb[2]).abs()) / 3.0;
        let mut m = (d * gain).clamp(0.0, 1.0);
        if invert {
            m = 1.0 - m;
        }
        if premult {
            let old = pa[3];
            let k = if old > EPS { m / old } else { 0.0 };
            out.px[i] = [pa[0] * k, pa[1] * k, pa[2] * k, m];
        } else {
            out.px[i] = [pa[0], pa[1], pa[2], m];
        }
    }
    out
}

// ---------------------------------------------------------------------------
pub fn color_map<F: Fn([f32; 4]) -> [f32; 4] + Sync + Send>(img: &Image, f: F) -> Image {
    let mut out = Image::new(img.w, img.h);
    out.px
        .par_iter_mut()
        .zip(img.px.par_iter())
        .for_each(|(o, p)| *o = f(*p));
    out
}

pub fn adjust_hsv(img: &Image, dh: f32, ds: f32, dv: f32) -> Image {
    color_map(img, |p| {
        straight(p, |s| {
            let mut hsv = rgb_to_hsv(s[0], s[1], s[2]);
            hsv[0] += dh;
            hsv[1] = (hsv[1] * (1.0 + ds)).clamp(0.0, 1.0);
            hsv[2] = (hsv[2] * (1.0 + dv)).max(0.0);
            let rgb = hsv_to_rgb(hsv[0], hsv[1], hsv[2]);
            [rgb[0], rgb[1], rgb[2], s[3]]
        })
    })
}

pub fn hue_curves(img: &Image, hue: f32, sat: f32, gain: f32, mix_amt: f32) -> Image {
    color_map(img, |p| {
        let q = straight(p, |s| {
            let mut hsv = rgb_to_hsv(s[0], s[1], s[2]);
            hsv[0] += hue;
            hsv[1] = (hsv[1] * sat).clamp(0.0, 1.0);
            hsv[2] = hsv[2] * gain;
            let rgb = hsv_to_rgb(hsv[0], hsv[1], hsv[2]);
            [rgb[0], rgb[1], rgb[2], s[3]]
        });
        lerp4(p, q, mix_amt)
    })
}

pub fn color_correct(img: &Image, lift: f32, gamma: f32, gain: f32, sat: f32, mix_amt: f32) -> Image {
    // A typical grade only moves gain. Avoid the three per-pixel `powf` calls
    // when gamma is neutral, and skip the luma pass when saturation is 1.
    let inv_gamma = 1.0 / gamma.max(0.01);
    let use_pow = (inv_gamma - 1.0).abs() > 1e-6;
    let use_lift = lift.abs() > 1e-6;
    let use_sat = (sat - 1.0).abs() > 1e-6;
    let full_mix = mix_amt >= 0.999999;
    color_map(img, |p| {
        let q = straight(p, |s| {
            let mut o = [0.0f32; 3];
            for c in 0..3 {
                let mut v = s[c] * gain;
                if use_lift {
                    v += lift * (1.0 - s[c]);
                }
                let v = v.max(0.0);
                o[c] = if use_pow { v.powf(inv_gamma) } else { v };
            }
            if use_sat {
                let l = 0.2126 * o[0] + 0.7152 * o[1] + 0.0722 * o[2];
                for c in 0..3 {
                    o[c] = l + (o[c] - l) * sat;
                }
            }
            [o[0], o[1], o[2], s[3]]
        });
        if full_mix {
            q
        } else {
            lerp4(p, q, mix_amt)
        }
    })
}

pub fn contrast_lum(img: &Image, contrast: f32, pivot: f32) -> Image {
    color_map(img, |p| {
        straight(p, |s| {
            let l = 0.2126 * s[0] + 0.7152 * s[1] + 0.0722 * s[2];
            let d = (l - pivot) * (contrast - 1.0);
            [s[0] + d, s[1] + d, s[2] + d, s[3]]
        })
    })
}

pub fn contrast_rgb(img: &Image, contrast: f32) -> Image {
    color_map(img, |p| {
        straight(p, |s| {
            [
                (s[0] - 0.5) * contrast + 0.5,
                (s[1] - 0.5) * contrast + 0.5,
                (s[2] - 0.5) * contrast + 0.5,
                s[3],
            ]
        })
    })
}

pub fn gamma(img: &Image, g: f32) -> Image {
    color_map(img, |p| {
        straight(p, |s| {
            [
                s[0].max(0.0).powf(1.0 / g),
                s[1].max(0.0).powf(1.0 / g),
                s[2].max(0.0).powf(1.0 / g),
                s[3],
            ]
        })
    })
}

pub fn brightness(img: &Image, gain: f32, offset: f32) -> Image {
    color_map(img, |p| {
        straight(p, |s| {
            [
                s[0] * gain + offset,
                s[1] * gain + offset,
                s[2] * gain + offset,
                s[3],
            ]
        })
    })
}

pub fn add_color(img: &Image, c: [f32; 4]) -> Image {
    color_map(img, |p| {
        [
            p[0] + c[0] * c[3],
            p[1] + c[1] * c[3],
            p[2] + c[2] * c[3],
            p[3],
        ]
    })
}

pub fn invert(img: &Image, amount: f32) -> Image {
    color_map(img, |p| {
        let a = p[3];
        lerp4(p, [a - p[0], a - p[1], a - p[2], a], amount)
    })
}

pub fn fade(img: &Image, amount: f32, c: [f32; 4]) -> Image {
    // Natron-style fade-to-colour changes the visible RGB only. The incoming
    // alpha stays authoritative, including when the fade colour is translucent.
    let t = amount.clamp(0.0, 1.0);
    let target = [c[0] * c[3], c[1] * c[3], c[2] * c[3]];
    color_map(img, |p| {
        [
            target[0] + (p[0] - target[0]) * t,
            target[1] + (p[1] - target[1]) * t,
            target[2] + (p[2] - target[2]) * t,
            p[3],
        ]
    })
}

pub fn expand(img: &Image, amount: f32) -> Image {
    gamma(img, 1.0 + amount * 2.0)
}

pub fn compress(img: &Image, amount: f32) -> Image {
    gamma(img, 1.0 / (1.0 + amount * 2.0))
}

pub fn clamp_signal(img: &Image, low: f32, high: f32) -> Image {
    color_map(img, |p| {
        [
            p[0].clamp(low, high),
            p[1].clamp(low, high),
            p[2].clamp(low, high),
            p[3],
        ]
    })
}

pub fn color_space(img: &Image, mode: usize) -> Image {
    color_map(img, |p| {
        straight(p, |s| {
            let f = |x: f32| -> f32 {
                match mode {
                    0 => crate::engine::srgb_to_linear(x),
                    1 => crate::engine::linear_to_srgb(x),
                    2 => (10f32.powf(x.clamp(0.0, 1.0)) - 1.0) / 9.0,
                    _ => (1.0 + 9.0 * x.max(0.0)).log10(),
                }
            };
            [f(s[0]), f(s[1]), f(s[2]), s[3]]
        })
    })
}

/// Colour-space conversion driven by an OpenColorIO transform chain.
///
/// The chain is resolved once by the caller, so this only pays for the maths.
/// Pixels are un-premultiplied for the transform and re-premultiplied after,
/// because OCIO transforms are defined on straight colour.
pub fn ocio_convert(img: &Image, processor: &crate::engine::ocio::Processor) -> Image {
    if processor.is_identity() {
        return img.clone();
    }
    let mut out = img.clone();
    processor.apply_rgba_buffer(&mut out.px);
    out
}

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

fn warp<F: Fn(usize, usize) -> (f32, f32) + Sync + Send>(img: &Image, map: F, wrap: bool) -> Image {
    let w = img.w;
    let h = img.h;
    let mut out = Image::new(w, h);
    out.px
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w {
                let (sx, sy) = map(x, y);
                row[x] = img.sample(sx, sy, wrap);
            }
        });
    out
}

/// Combined 2D transform: scale and rotate around a pivot, then translate.
/// The inverse mapping is what `warp` needs, so the forward motion of the
/// content is `t + R * S * (p - pivot) + pivot`, matching the Rotate and Scale
/// nodes while keeping translation in source pixels.
#[allow(clippy::too_many_arguments)]
pub fn transform2d(
    img: &Image,
    dx: f32,
    dy: f32,
    sx: f32,
    sy: f32,
    angle_deg: f32,
    cx: f32,
    cy: f32,
    wrap: bool,
) -> Image {
    let a = -angle_deg.to_radians();
    let (sin, cos) = a.sin_cos();
    let (ox, oy) = (cx * img.w as f32, cy * img.h as f32);
    let sx = sx.abs().max(0.001);
    let sy = sy.abs().max(0.001);
    warp(
        img,
        move |x, y| {
            let qx = x as f32 - dx - ox;
            let qy = y as f32 - dy - oy;
            let rx = qx * cos - qy * sin;
            let ry = qx * sin + qy * cos;
            (rx / sx + ox, ry / sy + oy)
        },
        wrap,
    )
}

/// Plain translation, kept as the common case and used by the tracker nodes.
pub fn move2d(img: &Image, dx: f32, dy: f32, wrap: bool) -> Image {
    transform2d(img, dx, dy, 1.0, 1.0, 0.0, 0.5, 0.5, wrap)
}

pub fn rotate(img: &Image, angle_deg: f32, cx: f32, cy: f32) -> Image {
    let a = -angle_deg.to_radians();
    let (sin, cos) = a.sin_cos();
    let (ox, oy) = (cx * img.w as f32, cy * img.h as f32);
    warp(
        img,
        move |x, y| {
            let px = x as f32 - ox;
            let py = y as f32 - oy;
            (px * cos - py * sin + ox, px * sin + py * cos + oy)
        },
        false,
    )
}

pub fn scale(img: &Image, sx: f32, sy: f32, cx: f32, cy: f32) -> Image {
    let (ox, oy) = (cx * img.w as f32, cy * img.h as f32);
    let sx = sx.max(0.001);
    let sy = sy.max(0.001);
    warp(
        img,
        move |x, y| {
            (
                (x as f32 - ox) / sx + ox,
                (y as f32 - oy) / sy + oy,
            )
        },
        false,
    )
}

pub fn corner_pin(img: &Image, tl: [f32; 2], tr: [f32; 2], br: [f32; 2], bl: [f32; 2]) -> Image {
    quad_warp(
        img,
        [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        [tl, tr, br, bl],
    )
}

/// Warp the source quad to the destination quad. Both quads are in normalised
/// image coordinates, in TL / TR / BR / BL order. This is the perspective
/// primitive used by CornerPin and by the planar tracker.
pub fn quad_warp(img: &Image, src_quad: [[f32; 2]; 4], dst_quad: [[f32; 2]; 4]) -> Image {
    let w = img.w as f32;
    let h = img.h as f32;
    let m = homography(&src_quad, &dst_quad);
    let Some(inv) = mat3_inverse(&m) else {
        return img.clone();
    };
    warp(
        img,
        move |x, y| {
            let u = x as f32 / w;
            let v = y as f32 / h;
            let d = inv[2][0] * u + inv[2][1] * v + inv[2][2];
            if d.abs() < 1e-9 {
                return (-1.0, -1.0);
            }
            let su = (inv[0][0] * u + inv[0][1] * v + inv[0][2]) / d;
            let sv = (inv[1][0] * u + inv[1][1] * v + inv[1][2]) / d;
            (su * w, sv * h)
        },
        false,
    )
}

/// The homography that maps `src` onto `dst`, in whatever space the two quads
/// are given in. Both are normally normalised image coordinates. Exposed so
/// the viewer can place an overlay in the same space as a warped image.
pub fn quad_homography(src: &[[f32; 2]; 4], dst: &[[f32; 2]; 4]) -> [[f64; 3]; 3] {
    let m = homography(src, dst);
    m.map(|row| row.map(|v| v as f64))
}

/// Warp an image with a precomputed normalised-space `src -> dst`
/// homography. Sampling is done through the inverse, so content that was at
/// `src` lands on `dst`.
pub fn warp_homography(img: &Image, m: &[[f64; 3]; 3]) -> Image {
    let w = img.w as f32;
    let h = img.h as f32;
    let Some(inv) = crate::engine::tracking::invert_homography(m) else {
        return img.clone();
    };
    warp(
        img,
        move |x, y| {
            let (u, v) = (x as f64 / w as f64, y as f64 / h as f64);
            let d = inv[2][0] * u + inv[2][1] * v + inv[2][2];
            if d.abs() < 1e-9 {
                return (-1.0, -1.0);
            }
            let su = ((inv[0][0] * u + inv[0][1] * v + inv[0][2]) / d) as f32;
            let sv = ((inv[1][0] * u + inv[1][1] * v + inv[1][2]) / d) as f32;
            (su * w, sv * h)
        },
        false,
    )
}

fn homography(src: &[[f32; 2]], dst: &[[f32; 2]]) -> [[f32; 3]; 3] {
    // Solve for the 8 unknowns h11..h32 with h33 = 1.
    let mut a = [[0.0f64; 9]; 8];
    for (i, (s, d)) in src.iter().zip(dst).take(4).enumerate() {
        let (x, y) = (s[0] as f64, s[1] as f64);
        let (u, v) = (d[0] as f64, d[1] as f64);
        a[i * 2] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        a[i * 2 + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }
    // Gaussian elimination.
    for col in 0..8 {
        let mut piv = col;
        for r in col + 1..8 {
            if a[r][col].abs() > a[piv][col].abs() {
                piv = r;
            }
        }
        a.swap(col, piv);
        let d = a[col][col];
        if d.abs() < 1e-12 {
            return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        }
        for c in col..9 {
            a[col][c] /= d;
        }
        for r in 0..8 {
            if r != col {
                let f = a[r][col];
                if f.abs() > 0.0 {
                    for c in col..9 {
                        a[r][c] -= f * a[col][c];
                    }
                }
            }
        }
    }
    [
        [a[0][8] as f32, a[1][8] as f32, a[2][8] as f32],
        [a[3][8] as f32, a[4][8] as f32, a[5][8] as f32],
        [a[6][8] as f32, a[7][8] as f32, 1.0],
    ]
}

fn mat3_inverse(m: &[[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let a = m[0][0];
    let b = m[0][1];
    let c = m[0][2];
    let d = m[1][0];
    let e = m[1][1];
    let f = m[1][2];
    let g = m[2][0];
    let h = m[2][1];
    let i = m[2][2];
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-12 {
        return None;
    }
    let id = 1.0 / det;
    Some([
        [
            (e * i - f * h) * id,
            (c * h - b * i) * id,
            (b * f - c * e) * id,
        ],
        [
            (f * g - d * i) * id,
            (a * i - c * g) * id,
            (c * d - a * f) * id,
        ],
        [
            (d * h - e * g) * id,
            (b * g - a * h) * id,
            (a * e - b * d) * id,
        ],
    ])
}

// ---------------------------------------------------------------------------
// Generators
// ---------------------------------------------------------------------------

/// Two-colour gradient between normalised start/end points. The endpoints are
/// editable in the viewer, so the falloff direction and length come directly
/// from those handles instead of a single angle value.
pub fn ramp(w: usize, h: usize, a: [f32; 4], b: [f32; 4], start: [f32; 2], end: [f32; 2]) -> Image {
    let sx = start[0] * w as f32;
    let sy = start[1] * h as f32;
    let dx = end[0] * w as f32 - sx;
    let dy = end[1] * h as f32 - sy;
    let len2 = dx * dx + dy * dy;
    let mut out = Image::new(w, h);
    out.px
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            let py = y as f32 + 0.5;
            for (x, pixel) in row.iter_mut().enumerate() {
                let px = x as f32 + 0.5;
                let t = if len2 <= EPS {
                    0.0
                } else {
                    (((px - sx) * dx + (py - sy) * dy) / len2).clamp(0.0, 1.0)
                };
                *pixel = lerp4(a, b, t);
            }
        });
    out
}

pub fn color_wheel(
    w: usize,
    h: usize,
    radius: f32,
    saturation: f32,
    rotate_deg: f32,
    value: f32,
) -> Image {
    let mut out = Image::new(w, h);
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let rad = radius.min(1.0) * w.min(h) as f32 * 0.5;
    out.px
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                if d > rad {
                    row[x] = [0.0, 0.0, 0.0, 0.0];
                    continue;
                }
                let ang = dy.atan2(dx).to_degrees() + rotate_deg;
                let s = saturation * (d / rad);
                let rgb = hsv_to_rgb(ang, s.clamp(0.0, 1.0), value);
                let edge = smoothstep(rad, rad - 1.5, d);
                row[x] = [rgb[0] * edge, rgb[1] * edge, rgb[2] * edge, edge];
            }
        });
    out
}

fn hash2(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(374761393) ^ (y as u32).wrapping_mul(668265263);
    h ^= seed.wrapping_mul(2246822519);
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
}

fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let xi = x.floor() as i32;
    let yi = y.floor() as i32;
    let xf = x - xi as f32;
    let yf = y - yi as f32;
    let u = xf * xf * (3.0 - 2.0 * xf);
    let v = yf * yf * (3.0 - 2.0 * yf);
    let a = hash2(xi, yi, seed);
    let b = hash2(xi + 1, yi, seed);
    let c = hash2(xi, yi + 1, seed);
    let d = hash2(xi + 1, yi + 1, seed);
    let top = a + (b - a) * u;
    let bot = c + (d - c) * u;
    top + (bot - top) * v
}

fn hash3(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(374761393)
        ^ (y as u32).wrapping_mul(668265263)
        ^ (z as u32).wrapping_mul(1442695041);
    h ^= seed.wrapping_mul(2246822519);
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
}

/// Trilinear value noise with a third dimension used as time. Keeping the
/// same hashing family as the 2D generator means Noise and HeatDistortion
/// share one visual language while the latter can evolve smoothly.
pub fn value_noise_3d(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let xi = x.floor() as i32;
    let yi = y.floor() as i32;
    let zi = z.floor() as i32;
    let xf = x - xi as f32;
    let yf = y - yi as f32;
    let zf = z - zi as f32;
    let sx = xf * xf * (3.0 - 2.0 * xf);
    let sy = yf * yf * (3.0 - 2.0 * yf);
    let sz = zf * zf * (3.0 - 2.0 * zf);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let corner = |dx: i32, dy: i32, dz: i32| hash3(xi + dx, yi + dy, zi + dz, seed);
    let x00 = lerp(corner(0, 0, 0), corner(1, 0, 0), sx);
    let x10 = lerp(corner(0, 1, 0), corner(1, 1, 0), sx);
    let x01 = lerp(corner(0, 0, 1), corner(1, 0, 1), sx);
    let x11 = lerp(corner(0, 1, 1), corner(1, 1, 1), sx);
    lerp(lerp(x00, x10, sy), lerp(x01, x11, sy), sz)
}

/// Static fractal value noise. There is no built-in time axis: keying Scale,
/// Octaves, Seed or Monochrome is the way to animate the pattern, which keeps
/// Noise consistent with every other parameterised node.
pub fn noise(w: usize, h: usize, scale: f32, octaves: i32, seed: i32, mono: bool) -> Image {
    let mut out = Image::new(w, h);
    let s = scale.max(0.1);
    out.px
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w {
                let mut amp = 0.5f32;
                let mut freq = 1.0f32;
                let mut acc = 0.0f32;
                let mut norm = 0.0f32;
                for _ in 0..octaves.max(1) {
                    let n = value_noise(
                        x as f32 / s * freq,
                        y as f32 / s * freq,
                        seed as u32 + (freq as u32),
                    );
                    acc += n * amp;
                    norm += amp;
                    amp *= 0.5;
                    freq *= 2.0;
                }
                let n = (acc / norm.max(1e-6)).clamp(0.0, 1.0);
                row[x] = if mono {
                    [n, n, n, 1.0]
                } else {
                    let sample = |ox: f32, oy: f32, extra: u32| {
                        value_noise(x as f32 / s + ox, y as f32 / s + oy, seed as u32 + extra)
                    };
                    let r = sample(0.0, 0.0, 0);
                    let g = sample(11.3, 7.1, 17);
                    let b = sample(23.7, 19.9, 31);
                    [r, g, b, 1.0]
                };
            }
        });
    out
}

/// Sample a closed cubic Bezier mask into a polyline in normalised image
/// coordinates. Handles that were never edited are derived from neighbouring
/// points, so legacy polygon masks become smooth splines.
pub fn mask_path(points: &[MaskPoint], steps_per_segment: usize) -> Vec<[f32; 2]> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    let steps = steps_per_segment.max(2);
    let mut out = Vec::with_capacity(n * steps + 1);
    for i in 0..n {
        let p = &points[i];
        let prev = points[(i + n - 1) % n].pos;
        let next = points[(i + 1) % n].pos;
        let (_, out_off) = p.effective_handles(prev, next);

        let q = &points[(i + 1) % n];
        let q_prev = p.pos;
        let q_next = points[(i + 2) % n].pos;
        let (in_off_q, _) = q.effective_handles(q_prev, q_next);

        let p0 = p.pos;
        let p1 = [p0[0] + out_off[0], p0[1] + out_off[1]];
        let p2 = [q.pos[0] + in_off_q[0], q.pos[1] + in_off_q[1]];
        let p3 = q.pos;
        for s in 0..steps {
            out.push(cubic_2d(p0, p1, p2, p3, s as f32 / steps as f32));
        }
    }
    out.push(out[0]);
    out
}

fn cubic_2d(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    let a = u * u * u;
    let b = 3.0 * u * u * t;
    let c = 3.0 * u * t * t;
    let d = t * t * t;
    [
        p0[0] * a + p1[0] * b + p2[0] * c + p3[0] * d,
        p0[1] * a + p1[1] * b + p2[1] * c + p3[1] * d,
    ]
}

#[derive(Clone, Copy)]
struct MaskEdge {
    a: (f32, f32),
    b: (f32, f32),
    /// Feather width in output pixels at each endpoint. Interpolating between
    /// them keeps the feather height continuous across handles.
    soft_a: f32,
    soft_b: f32,
    /// Position of this sampled sub-segment inside its full Bezier span.
    t0: f32,
}

/// Tessellate a point set into pixel-space edges for the signed-distance
/// raster. Roto has already applied its transform to every point, so this is
/// the single source of truth for splines, rotated rectangles and ellipses.
fn sampled_mask_edges(
    points: &[MaskPoint],
    steps_per_segment: usize,
    full_w: usize,
    full_h: usize,
    soft: f32,
    base: f32,
) -> Vec<MaskEdge> {
    let path = mask_path(points, steps_per_segment);
    path.windows(2)
        .enumerate()
        .map(|(i, seg)| {
            let pi = (i / steps_per_segment) % points.len();
            let qi = (pi + 1) % points.len();
            MaskEdge {
                a: (seg[0][0] * full_w as f32, seg[0][1] * full_h as f32),
                b: (seg[1][0] * full_w as f32, seg[1][1] * full_h as f32),
                soft_a: soft + points[pi].falloff.max(0.0) * base,
                soft_b: soft + points[qi].falloff.max(0.0) * base,
                t0: (i % steps_per_segment) as f32 / steps_per_segment as f32,
            }
        })
        .collect()
}

/// Alpha from the sampled outline: opaque inside, feathered outward from the
/// boundary, with per-point falloff blended along each segment.
fn polygon_mask_alpha(px: f32, py: f32, edges: &[MaskEdge], steps_per_segment: usize, soft: f32) -> f32 {
    let inside = point_in_poly(px, py, edges);
    let (dist, local_soft) = edges.iter().fold(
        (f32::INFINITY, soft),
        |(best, best_soft), e| {
            let (d, t) = point_segment_distance(px, py, e.a.0, e.a.1, e.b.0, e.b.1);
            if d < best {
                let u = e.t0 + t / steps_per_segment as f32;
                (d, e.soft_a + (e.soft_b - e.soft_a) * u)
            } else {
                (best, best_soft)
            }
        },
    );
    let sd = if inside { dist } else { -dist };
    soft_ramp(sd, local_soft)
}

/// Full-quality Bezier tessellation, matching the original rasteriser.
pub const MASK_FULL_STEPS: usize = 12;
/// Proxy tessellation. Six samples per span keep the silhouette readable
/// while a point is being edited, at half the edge cost of full quality.
pub const MASK_PROXY_STEPS: usize = 6;

/// Pixel rectangle a mask can affect. Everything outside it is transparent
/// for a non-inverted shape, so a 4K frame only needs the covered region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaskBounds {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl MaskBounds {
    pub fn empty() -> Self {
        Self { x: 0, y: 0, w: 0, h: 0 }
    }

    pub fn is_empty(self) -> bool {
        self.w == 0 || self.h == 0
    }
}

/// Compute the feather-expanded bounds of one shape in output pixels.
///
/// Inverted shapes cover the whole frame by definition and keep the full
/// rectangle. Bezier control points are sampled with the same tessellation as
/// the rasteriser, so a handle cannot pull coverage outside the returned box.
pub fn mask_shape_bounds(
    w: usize,
    h: usize,
    shape: usize,
    softness: f32,
    invert: bool,
    points: &[MaskPoint],
) -> Option<MaskBounds> {
    mask_shape_bounds_with_steps(w, h, shape, softness, invert, points, MASK_FULL_STEPS)
}

/// Same bounds calculation with an explicit tessellation. Proxy previews use
/// fewer samples, so the box must be derived from the same sampled path.
pub fn mask_shape_bounds_with_steps(
    w: usize,
    h: usize,
    shape: usize,
    softness: f32,
    invert: bool,
    points: &[MaskPoint],
    steps_per_segment: usize,
) -> Option<MaskBounds> {
    if points.len() < 2 {
        return None;
    }
    if invert {
        return Some(MaskBounds { x: 0, y: 0, w, h });
    }
    let base = w.min(h) as f32;
    let mut max_falloff: f32 = 0.0;
    for p in points {
        max_falloff = max_falloff.max(p.falloff.max(0.0) * base);
    }
    // The rasteriser adds per-point falloff to the node's feather width, so
    // the two must be summed here. Using max() clipped the supplied comp's
    // 8 px feather + 9.7 px point falloff down to 9.7 px. Four pixels of slack
    // then cover tessellation and point-in-polygon tie decisions.
    let margin = softness.max(0.0) + max_falloff + 4.0;

    // Shapes with a full point set are sampled through the same path as the
    // rasteriser. A rotated rectangle or ellipse no longer has axis-aligned
    // extrema at its on-curve points, so using raw points here would clip the
    // feather near the rotated tips. The legacy two-point rectangle/ellipse
    // form is still analytic and keeps its original bounds.
    let sampled = shape == 0 || points.len() >= 3;
    let (min_x, max_x, min_y, max_y) = if sampled {
        let path = mask_path(points, steps_per_segment);
        if path.is_empty() {
            return None;
        }
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for p in path {
            min_x = min_x.min(p[0]);
            min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]);
            max_y = max_y.max(p[1]);
        }
        (min_x, max_x, min_y, max_y)
    } else {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for p in points {
            min_x = min_x.min(p.pos[0]);
            min_y = min_y.min(p.pos[1]);
            max_x = max_x.max(p.pos[0]);
            max_y = max_y.max(p.pos[1]);
        }
        (min_x, max_x, min_y, max_y)
    };
    if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
        return None;
    }

    let x = (((min_x - margin / w as f32) * w as f32).floor().max(0.0) as usize).min(w);
    let y = (((min_y - margin / h as f32) * h as f32).floor().max(0.0) as usize).min(h);
    let x1 = (((max_x + margin / w as f32) * w as f32).ceil().min(w as f32) as usize).max(x);
    let y1 = (((max_y + margin / h as f32) * h as f32).ceil().min(h as f32) as usize).max(y);
    if x == x1 || y == y1 {
        None
    } else {
        Some(MaskBounds { x, y, w: x1 - x, h: y1 - y })
    }
}

/// Rasterise a drawable mask. Shape 0 is a closed Bezier spline, 1 a rectangle
/// and 2 an ellipse. With three or more points all shapes use the sampled
/// outline, so a Roto transform rotates and scales them exactly like a spline;
/// the legacy two-point rectangle/ellipse form keeps its analytic primitive.
/// Positions and handle offsets are normalised; `softness` is in output pixels
/// and `falloff` adds local feather relative to the smaller image dimension.
/// Alpha is premultiplied white, ready for the universal Mask input.
pub fn mask_shape(
    w: usize,
    h: usize,
    shape: usize,
    softness: f32,
    invert: bool,
    points: &[MaskPoint],
) -> Image {
    raster_mask_shape(
        w, h, 0, 0, w, h, shape, softness, invert, points, MASK_FULL_STEPS,
    )
}

/// Rasterise only the region returned by [`mask_shape_bounds`], preserving the
/// full-frame pixel grid through `full_w`/`full_h` and `origin`.
pub fn mask_shape_bounded(
    full_w: usize,
    full_h: usize,
    bounds: MaskBounds,
    shape: usize,
    softness: f32,
    invert: bool,
    points: &[MaskPoint],
) -> Image {
    mask_shape_bounded_with_steps(
        full_w,
        full_h,
        bounds,
        shape,
        softness,
        invert,
        points,
        MASK_FULL_STEPS,
    )
}

/// Bounded raster with an explicit Bezier tessellation for proxy previews.
pub fn mask_shape_bounded_with_steps(
    full_w: usize,
    full_h: usize,
    bounds: MaskBounds,
    shape: usize,
    softness: f32,
    invert: bool,
    points: &[MaskPoint],
    steps_per_segment: usize,
) -> Image {
    if bounds.is_empty() {
        return Image::new(0, 0);
    }
    raster_mask_shape(
        full_w,
        full_h,
        bounds.x,
        bounds.y,
        bounds.w,
        bounds.h,
        shape,
        softness,
        invert,
        points,
        steps_per_segment,
    )
}

#[allow(clippy::too_many_arguments)]
fn raster_mask_shape(
    full_w: usize,
    full_h: usize,
    origin_x: usize,
    origin_y: usize,
    region_w: usize,
    region_h: usize,
    shape: usize,
    softness: f32,
    invert: bool,
    points: &[MaskPoint],
    steps_per_segment: usize,
) -> Image {
    let steps_per_segment = steps_per_segment.max(2);
    let mut out = Image::new(region_w, region_h);
    if points.len() < 2 {
        return out;
    }
    let base = full_w.min(full_h) as f32;
    let soft = softness.max(0.0);

    // A full point set is rasterised through the sampled path. This is what
    // lets Rectangle and Ellipse follow Roto's aspect-correct translate,
    // rotate and scale instead of being rebuilt as an axis-aligned primitive
    // from two corners. Only the legacy two-point form stays analytic.
    let sampled = shape == 0 || points.len() >= 3;
    let edges: Vec<MaskEdge> = if sampled {
        sampled_mask_edges(points, steps_per_segment, full_w, full_h, soft, base)
    } else {
        Vec::new()
    };

    let (cx, cy, rx, ry) = {
        let a = points[0].pos;
        let b = points[2.min(points.len() - 1)].pos;
        (
            (a[0] + b[0]) * 0.5 * full_w as f32,
            (a[1] + b[1]) * 0.5 * full_h as f32,
            ((a[0] - b[0]) * 0.5 * full_w as f32).abs().max(0.5),
            ((a[1] - b[1]) * 0.5 * full_h as f32).abs().max(0.5),
        )
    };

    out.px
        .par_chunks_mut(region_w)
        .enumerate()
        .for_each(|(y, row)| {
            // Use full-frame pixel centres even for a sub-rectangle. This is
            // bit-identical to the full-frame raster and avoids one-LSB
            // changes along feathered edges.
            let py = (origin_y + y) as f32 + 0.5;
            for (x, pixel) in row.iter_mut().enumerate() {
                let px = (origin_x + x) as f32 + 0.5;
                let mut alpha = if sampled {
                    polygon_mask_alpha(px, py, &edges, steps_per_segment, soft)
                } else if shape == 1 {
                    let qx = (px - cx).abs() - rx;
                    let qy = (py - cy).abs() - ry;
                    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
                    let sd = -(outside + qx.max(qy).min(0.0));
                    soft_ramp(sd, soft)
                } else {
                    let nx = (px - cx) / rx.max(0.5);
                    let ny = (py - cy) / ry.max(0.5);
                    let r = (nx * nx + ny * ny).sqrt();
                    let sd = (1.0 - r) * rx.min(ry);
                    soft_ramp(sd, soft)
                };
                if invert {
                    alpha = 1.0 - alpha;
                }
                *pixel = [alpha, alpha, alpha, alpha];
            }
        });
    out
}

/// Feather grows outward from the spline: the boundary is fully opaque and
/// alpha falls to zero at `soft` pixels outside it.
fn soft_ramp(sd: f32, soft: f32) -> f32 {
    if soft <= 0.5 {
        if sd >= 0.0 { 1.0 } else { 0.0 }
    } else {
        let t = ((sd + soft) / soft).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// Distance to a segment and the clamped projection parameter, used to blend
/// the feather width between the segment's two endpoints.
fn point_segment_distance(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> (f32, f32) {
    let dx = bx - ax;
    let dy = by - ay;
    let len2 = dx * dx + dy * dy;
    if len2 <= EPS {
        return (((px - ax).powi(2) + (py - ay).powi(2)).sqrt(), 0.0);
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
    (
        ((px - (ax + t * dx)).powi(2) + (py - (ay + t * dy)).powi(2)).sqrt(),
        t,
    )
}

fn point_in_poly(px: f32, py: f32, edges: &[MaskEdge]) -> bool {
    let mut inside = false;
    for e in edges {
        let (ax, ay) = e.a;
        let (bx, by) = e.b;
        let crosses = (ay > py) != (by > py)
            && px < (bx - ax) * (py - ay) / (by - ay) + ax;
        if crosses {
            inside = !inside;
        }
    }
    inside
}

/// Vertical A/B comparison wipe: A on the left of `position`, B on the right.
/// B is resized to A when the two buffers have different dimensions so the
/// split is always a clean single image.
pub fn wipe_compare(a: &Image, b: &Image, position: f32) -> Image {
    let mut out = a.clone();
    let resized;
    let b_ref = if b.w == a.w && b.h == a.h {
        b
    } else {
        resized = b.resized(a.w, a.h);
        &resized
    };
    let split = (position.clamp(0.0, 1.0) * a.w as f32).round() as usize;
    for y in 0..a.h {
        let row = y * a.w;
        for x in split..a.w {
            out.px[row + x] = b_ref.px[row + x];
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Natron-style native operators
// ---------------------------------------------------------------------------

fn channel_component(p: [f32; 4], channel: usize) -> f32 {
    // Matches the enumeration labels used by ZCompose, Premult and Unpremult.
    match channel {
        0 => p[3], // Alpha
        1 => p[0], // Red
        2 => p[1], // Green
        3 => p[2], // Blue
        4 => luma(p),
        _ => 0.0,
    }
}

fn straight_image(src: &Image) -> Image {
    src.as_straight()
}

fn premul_image(src: &Image) -> Image {
    src.as_premultiplied()
}

/// Cut the image to a rectangle measured as insets from each edge.
/// `reformat` changes the output dimensions to the crop rectangle; otherwise
/// the original format is kept and the outside is filled with black or clamped
/// edge pixels.
pub fn crop(
    img: &Image,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    softness: f32,
    reformat: bool,
    black_outside: bool,
) -> Image {
    let x1 = (img.w as isize - right.round().max(0.0) as isize)
        .max(0)
        .min(img.w as isize);
    let y1 = (img.h as isize - bottom.round().max(0.0) as isize)
        .max(0)
        .min(img.h as isize);
    let x0 = (left.round().max(0.0) as isize).min(x1.saturating_sub(1).max(0));
    let y0 = (top.round().max(0.0) as isize).min(y1.saturating_sub(1).max(0));
    let x1 = x1.max(x0 + 1);
    let y1 = y1.max(y0 + 1);
    let w = if reformat {
        (x1 - x0) as usize
    } else {
        img.w
    };
    let h = if reformat {
        (y1 - y0) as usize
    } else {
        img.h
    };
    let mut out = Image::new(w, h);
    out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let sx = if reformat { x0 + x as isize } else { x as isize };
            let sy = if reformat { y0 + y as isize } else { y as isize };
            let inside = sx >= x0 && sx < x1 && sy >= y0 && sy < y1;
            let q = if black_outside {
                if inside {
                    img.get_clamped(sx, sy)
                } else {
                    [0.0; 4]
                }
            } else {
                let cx = sx.clamp(x0, x1 - 1);
                let cy = sy.clamp(y0, y1 - 1);
                img.get_clamped(cx, cy)
            };
            let edge = (sx - x0)
                .min(x1 - 1 - sx)
                .min(sy - y0)
                .min(y1 - 1 - sy)
                .max(0) as f32;
            let k = if softness > 0.0 && inside {
                smoothstep(0.0, softness, edge)
            } else {
                1.0
            };
            *p = [q[0] * k, q[1] * k, q[2] * k, q[3] * k];
        }
    });
    out
}

/// Resize an image to a project format, box, scale factor or aspect-fitting
/// rule. `force` crops/pads the result to the requested width and height.
#[allow(clippy::too_many_arguments)]
pub fn reformat(
    img: &Image,
    mode: usize,
    target_w: usize,
    target_h: usize,
    force: bool,
    center: bool,
    black_outside: bool,
) -> Image {
    let (mut rw, mut rh) = match mode {
        2 => {
            let s = target_w as f32 / img.w.max(1) as f32;
            (target_w, (img.h as f32 * s).round().max(1.0) as usize)
        }
        3 => {
            let s = target_h as f32 / img.h.max(1) as f32;
            ((img.w as f32 * s).round().max(1.0) as usize, target_h)
        }
        4 => {
            let s = (target_w as f32 / img.w.max(1) as f32)
                .min(target_h as f32 / img.h.max(1) as f32);
            (
                (img.w as f32 * s).round().max(1.0) as usize,
                (img.h as f32 * s).round().max(1.0) as usize,
            )
        }
        5 => {
            let s = (target_w as f32 / img.w.max(1) as f32)
                .max(target_h as f32 / img.h.max(1) as f32);
            (
                (img.w as f32 * s).round().max(1.0) as usize,
                (img.h as f32 * s).round().max(1.0) as usize,
            )
        }
        6 => (target_w, target_h),
        _ => (target_w, target_h),
    };
    if rw == img.w && rh == img.h && (mode == 0 || mode == 1) {
        return img.clone();
    }
    let resized = img.resized(rw, rh);
    if !force {
        return resized;
    }
    rw = target_w.max(1);
    rh = target_h.max(1);
    let mut out = Image::new(rw, rh);
    let ox = if center { (rw as isize - resized.w as isize) / 2 } else { 0 };
    let oy = if center { (rh as isize - resized.h as isize) / 2 } else { 0 };
    out.px.par_chunks_mut(rw).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let sx = x as isize - ox;
            let sy = y as isize - oy;
            if sx >= 0 && sy >= 0 && (sx as usize) < resized.w && (sy as usize) < resized.h {
                *p = resized.px[sy as usize * resized.w + sx as usize];
            } else if black_outside {
                *p = [0.0; 4];
            } else {
                *p = resized.get_clamped(sx, sy);
            }
        }
    });
    out
}

/// Rectangular min/max filter applied to alpha only. RGB is copied through so
/// matte operations never eat into the colour channels.
fn morphology_alpha(src: &Image, rx: i32, ry: i32, dilate: bool, black_boundary: bool) -> Image {
    if rx <= 0 && ry <= 0 {
        return src.clone();
    }
    let mut out = src.clone();
    out.px
        .par_chunks_mut(src.w)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, p) in row.iter_mut().enumerate() {
                let mut best = if dilate { f32::NEG_INFINITY } else { f32::INFINITY };
                for dy in -ry..=ry {
                    for dx in -rx..=rx {
                        let sx = x as isize + dx as isize;
                        let sy = y as isize + dy as isize;
                        let a = if black_boundary {
                            if sx >= 0 && sy >= 0 && (sx as usize) < src.w && (sy as usize) < src.h {
                                src.px[sy as usize * src.w + sx as usize][3]
                            } else {
                                0.0
                            }
                        } else {
                            src.get_clamped(sx, sy)[3]
                        };
                        if dilate {
                            best = best.max(a);
                        } else {
                            best = best.min(a);
                        }
                    }
                }
                p[3] = best;
            }
        });
    out
}

/// Erode or dilate the alpha channel with a rectangular structuring element.
/// A positive size grows the kernel; `size` pairs are half-widths, so CImg's
/// 2*size+1 footprint is reproduced. RGB is never filtered: with `unpremult`
/// off the stored premultiplied RGB is left untouched, and with it on the
/// straight colour is preserved while the new alpha is re-premultiplied.
#[allow(clippy::too_many_arguments)]
pub fn erode(
    img: &Image,
    size_x: i32,
    size_y: i32,
    dilate: bool,
    iterations: usize,
    black_boundary: bool,
    unpremult: bool,
    mix_amt: f32,
) -> Image {
    let work = if unpremult { straight_image(img) } else { img.clone() };
    let mut morphed = work;
    for _ in 0..iterations.max(1) {
        morphed = morphology_alpha(
            &morphed,
            size_x.max(0),
            size_y.max(0),
            dilate,
            black_boundary,
        );
    }
    if unpremult {
        morphed = premul_image(&morphed);
    }
    mix(img, &morphed, mix_amt)
}

/// Depth-sorted composite. The selected channel supplies Z for each layer;
/// lower values are nearer unless `reverse` is set. Missing pixels are far.
pub fn z_compose(
    fg: &Image,
    bg: &Image,
    channel: usize,
    reverse: bool,
    softness: f32,
    mix_amt: f32,
) -> Image {
    let mut out = Image::new(bg.w, bg.h);
    out.px.par_chunks_mut(bg.w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let a = fg.get_transparent(x as isize, y as isize);
            let b = bg.get_transparent(x as isize, y as isize);
            let da = depth_value(fg, channel, x, y);
            let db = depth_value(bg, channel, x, y);
            // Fully transparent/outside pixels have no usable depth: put them
            // at the far plane so real pixels always win the Z test.
            let da = if a[3] <= EPS && a[0] == 0.0 && a[1] == 0.0 && a[2] == 0.0 {
                1.0e6
            } else {
                da
            };
            let db = if b[3] <= EPS && b[0] == 0.0 && b[1] == 0.0 && b[2] == 0.0 {
                1.0e6
            } else {
                db
            };
            let d = if reverse { db - da } else { da - db };
            let t = if softness <= 0.0 {
                if d < 0.0 { 1.0 } else { 0.0 }
            } else {
                1.0 - smoothstep(-softness, softness, d)
            };
            *p = lerp4(b, a, t * mix_amt.clamp(0.0, 1.0));
        }
    });
    out
}

/// Read a depth value from a Z pass. A named EXR Z/depth channel wins when the
/// selector is set to `Z Pass`; otherwise the selected RGBA component is used.
pub(crate) fn depth_value(z: &Image, channel: usize, x: usize, y: usize) -> f32 {
    // ZCompose evaluates over the background format, while either input may
    // have been cropped or resized differently. Missing pixels are far away,
    // never an out-of-bounds index into the smaller layer.
    if x >= z.w || y >= z.h {
        return 1.0e6;
    }
    if channel == super::DEPTH_SOURCE_Z_PASS {
        for key in ["Z", "z", "Depth", "depth"] {
            if let Some(data) = z.channels.get(key) {
                let index = y * z.w + x;
                if index < data.len() {
                    return data[index];
                }
            }
        }
    }
    let index = y * z.w + x;
    channel_component(z.px[index], channel.min(4))
}

/// Z-buffer defocus. Pixels at `focus` keep their original sharpness; depth
/// away from that plane ramps across `range` into separate near and far blur
/// amounts. Lower depth is nearer unless `invert_z` is set. Without Z coverage
/// a pixel is left sharp so an unrelated pass cannot blur the whole frame.
#[allow(clippy::too_many_arguments)]
pub fn z_defocus(
    img: &Image,
    z: &Image,
    channel: usize,
    focus: f32,
    range: f32,
    max_radius: f32,
    near_blur: f32,
    far_blur: f32,
    invert_z: bool,
    passes: usize,
    mix_amt: f32,
) -> Image {
    if mix_amt <= 0.0 || max_radius <= 0.0 {
        return img.clone();
    }
    let has_named_depth = channel == super::DEFOCUS_DEPTH_Z_PASS
        && ["Z", "z", "Depth", "depth"]
            .iter()
            .any(|key| z.channels.contains_key(*key));
    let near = near_blur.clamp(0.0, 1.0);
    let far = far_blur.clamp(0.0, 1.0);
    let radius = max_radius.clamp(0.0, 500.0);
    let mut radii = Vec::with_capacity(img.w * img.h);
    for y in 0..img.h {
        for x in 0..img.w {
            let p = z.get_transparent(x as isize, y as isize);
            let covered = has_named_depth
                || p[3] > EPS
                || p[0].abs() > EPS
                || p[1].abs() > EPS
                || p[2].abs() > EPS;
            if !covered {
                radii.push(0);
                continue;
            }
            let d = depth_value(z, channel, x, y);
            if !d.is_finite() {
                radii.push(0);
                continue;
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
                (smoothstep(0.0, range, -offset), smoothstep(0.0, range, offset))
            };
            radii.push((radius * (near_t * near).max(far_t * far)).round() as i32);
        }
    }
    let blurred = blur_variable(img, &radii, passes);
    mix(img, &blurred, mix_amt)
}

fn grade_channel(
    v: f32,
    black_point: f32,
    white_point: f32,
    lift: f32,
    gain: f32,
    multiply: f32,
    offset: f32,
    gamma: f32,
    reverse: bool,
) -> f32 {
    let span = white_point - black_point;
    let a = if span.abs() < EPS {
        multiply
    } else {
        multiply * (gain - lift) / span
    };
    let b = offset + lift - a * black_point;
    let g = gamma.max(0.01);
    if reverse {
        let y = v.max(0.0).powf(g);
        if a.abs() < EPS { 0.0 } else { (y - b) / a }
    } else {
        (a * v + b).max(0.0).powf(1.0 / g)
    }
}

/// Natron Grade formula with per-channel black/white points, lift/gain,
/// multiply, offset and gamma. `reverse` applies the inverse transform.
#[allow(clippy::too_many_arguments)]
pub fn grade(
    img: &Image,
    black_point: [f32; 4],
    white_point: [f32; 4],
    lift: [f32; 4],
    gain: [f32; 4],
    multiply: [f32; 4],
    offset: [f32; 4],
    gamma: [f32; 4],
    reverse: bool,
    clamp_black: bool,
    clamp_white: bool,
    mix_amt: f32,
) -> Image {
    let mut out = Image::new(img.w, img.h);
    out.px.par_chunks_mut(img.w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let src = img.px[y * img.w + x];
            let mut q = src;
            // Grade is a colour operator: black/white points, lift/gain,
            // multiply, offset and gamma apply to RGB only. Alpha is carried
            // through untouched, including through the Mix blend below.
            for c in 0..3 {
                q[c] = grade_channel(
                    src[c],
                    black_point[c],
                    white_point[c],
                    lift[c],
                    gain[c],
                    multiply[c],
                    offset[c],
                    gamma[c],
                    reverse,
                );
            }
            if clamp_black {
                for c in 0..3 {
                    q[c] = q[c].max(0.0);
                }
            }
            if clamp_white {
                for c in 0..3 {
                    q[c] = q[c].min(1.0);
                }
            }
            *p = lerp4(src, q, mix_amt.clamp(0.0, 1.0));
        }
    });
    out
}

/// Multiply RGB by the selected channel (alpha by default).
pub fn premultiply_by(img: &Image, channel: usize, clamp: bool) -> Image {
    let mut out = img.clone();
    for (i, p) in out.px.iter_mut().enumerate() {
        let mut k = channel_component(img.px[i], channel);
        if clamp {
            k = k.clamp(0.0, 1.0);
        }
        p[0] *= k;
        p[1] *= k;
        p[2] *= k;
    }
    out
}

/// Premultiply node semantics. `channel == 4` is Natron-style `By = None`:
/// pixels are untouched, only the carried alpha state changes.
pub fn premultiply_state(img: &Image, channel: usize, clamp: bool) -> Image {
    if channel == 4 {
        let mut out = img.clone();
        out.alpha_state = AlphaState::Premultiplied;
        out
    } else {
        let mut out = premultiply_by(img, channel, clamp);
        out.alpha_state = AlphaState::Premultiplied;
        out
    }
}

/// Divide RGB by the selected channel (alpha by default).
pub fn unpremultiply_by(img: &Image, channel: usize, clamp: bool) -> Image {
    let mut out = img.clone();
    for (i, p) in out.px.iter_mut().enumerate() {
        let mut k = channel_component(img.px[i], channel);
        if clamp {
            k = k.clamp(0.0, 1.0);
        }
        if k.abs() > EPS {
            p[0] /= k;
            p[1] /= k;
            p[2] /= k;
        } else {
            p[0] = 0.0;
            p[1] = 0.0;
            p[2] = 0.0;
        }
    }
    out
}

/// Unpremultiply node semantics. `channel == 4` is Natron-style `By = None`:
/// pixels are untouched, only the carried alpha state changes.
pub fn unpremultiply_state(img: &Image, channel: usize, clamp: bool) -> Image {
    if channel == 4 {
        let mut out = img.clone();
        out.alpha_state = AlphaState::Straight;
        out
    } else {
        let mut out = unpremultiply_by(img, channel, clamp);
        out.alpha_state = AlphaState::Straight;
        out
    }
}

/// Wrap a blurred copy of the background around the foreground's alpha edge.
#[allow(clippy::too_many_arguments)]
pub fn lightwrap(
    fg: &Image,
    bg: &Image,
    size: f32,
    spread: f32,
    softness: f32,
    gain: f32,
    mix_amt: f32,
    screen: bool,
) -> Image {
    let mut alpha = Image::new(fg.w, fg.h);
    for (i, p) in alpha.px.iter_mut().enumerate() {
        let a = fg.px[i][3].clamp(0.0, 1.0);
        *p = [a, a, a, a];
    }
    let spread_px = spread.round().max(0.0) as i32;
    let grown = if spread_px > 0 {
        morphology_alpha(&alpha, spread_px, spread_px, true, false)
    } else {
        alpha
    };
    let edge = blur(&grown, softness.max(0.0), 2);
    let halo = blur(bg, size.max(0.0), 3);
    let mut out = Image::new(fg.w, fg.h);
    out.px.par_chunks_mut(fg.w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let a = fg.get_transparent(x as isize, y as isize);
            let b = halo.get_transparent(x as isize, y as isize);
            let d = edge.get_transparent(x as isize, y as isize)[3].clamp(0.0, 1.0);
            let wrap = (d - a[3].clamp(0.0, 1.0)).max(0.0);
            let mut w = [b[0] * gain * wrap, b[1] * gain * wrap, b[2] * gain * wrap, wrap];
            if screen {
                for c in 0..3 {
                    w[c] = 1.0 - (1.0 - a[c].clamp(0.0, 1.0)) * (1.0 - w[c].clamp(0.0, 1.0));
                }
            }
            let fa = a[3].clamp(0.0, 1.0);
            // The halo must carry alpha too, otherwise a premultiplied
            // composite (and the viewer's straighten step) discards it.
            let out_a = (fa + w[3].clamp(0.0, 1.0) * (1.0 - fa)).clamp(0.0, 1.0);
            let combined = [a[0] + w[0], a[1] + w[1], a[2] + w[2], out_a];
            *p = lerp4(a, combined, mix_amt.clamp(0.0, 1.0));
        }
    });
    out
}

/// Luminance formulas used by Natron's colour nodes.
pub fn luma_mode(p: [f32; 4], mode: usize) -> f32 {
    let (r, g, b) = (p[0], p[1], p[2]);
    match mode {
        1 => 0.2627 * r + 0.6780 * g + 0.0593 * b,
        2 => 0.3439664498 * r + 0.7281660966 * g - 0.0721325464 * b,
        3 => 0.2722287168 * r + 0.6740817658 * g + 0.0536895174 * b,
        4 => 0.2989 * r + 0.5866 * g + 0.1145 * b,
        5 => (r + g + b) / 3.0,
        6 => r.max(g).max(b),
        _ => luma(p),
    }
}

/// Scale saturation around the selected luminance.
pub fn saturation(
    img: &Image,
    amount: f32,
    luma_math: usize,
    clamp_black: bool,
    clamp_white: bool,
    unpremult: bool,
    mix_amt: f32,
) -> Image {
    let work = if unpremult { straight_image(img) } else { img.clone() };
    let mut out = Image::new(img.w, img.h);
    out.px.par_chunks_mut(img.w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let src = work.px[y * img.w + x];
            let l = luma_mode(src, luma_math);
            let mut q = [
                l + (src[0] - l) * amount,
                l + (src[1] - l) * amount,
                l + (src[2] - l) * amount,
                src[3],
            ];
            if clamp_black {
                for c in 0..3 {
                    q[c] = q[c].max(0.0);
                }
            }
            if clamp_white {
                for c in 0..3 {
                    q[c] = q[c].min(1.0);
                }
            }
            if unpremult {
                q[0] *= src[3];
                q[1] *= src[3];
                q[2] *= src[3];
            }
            *p = lerp4(img.px[y * img.w + x], q, mix_amt.clamp(0.0, 1.0));
        }
    });
    out
}

/// Compact 3x5 glyphs for ContactSheet's per-tile input badges. Keeping the
/// alphabet to digits avoids parsing/loading a system font for every proxy
/// rebuild, while still making the tile order readable in the viewer.
const CONTACT_DIGIT_ROWS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111], // 0
    [0b010, 0b110, 0b010, 0b010, 0b111], // 1
    [0b111, 0b001, 0b111, 0b100, 0b111], // 2
    [0b111, 0b001, 0b111, 0b001, 0b111], // 3
    [0b101, 0b101, 0b111, 0b001, 0b001], // 4
    [0b111, 0b100, 0b111, 0b001, 0b111], // 5
    [0b111, 0b100, 0b111, 0b101, 0b111], // 6
    [0b111, 0b001, 0b010, 0b010, 0b010], // 7
    [0b111, 0b101, 0b111, 0b101, 0b111], // 8
    [0b111, 0b101, 0b111, 0b001, 0b111], // 9
];

/// Source-over blend into the premultiplied float pixels used by `Image`.
fn blend_contact_badge(dst: &mut [f32; 4], color: [f32; 4], coverage: f32) {
    let a = (color[3].clamp(0.0, 1.0) * coverage).clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    for c in 0..3 {
        let src = color[c].clamp(0.0, 1.0) * a;
        dst[c] = src + dst[c] * (1.0 - a);
    }
    dst[3] = a + dst[3] * (1.0 - a);
}

/// Draw the one-based input number in the lower-left corner of a tile.
fn draw_contact_index(
    out: &mut Image,
    cell_x: usize,
    cell_y: usize,
    cell_w: usize,
    cell_h: usize,
    index: usize,
) {
    let label = (index + 1).to_string();
    if label.len() > 3 {
        return;
    }
    let scale = ((cell_w.min(cell_h) / 48).max(2)).min(12);
    let glyph_w = 3 * scale;
    let glyph_h = 5 * scale;
    let spacing = scale;
    let pad = scale;
    let text_w = label.len() * glyph_w + (label.len() - 1) * spacing;
    let badge_w = text_w + 2 * pad;
    let badge_h = glyph_h + 2 * pad;
    if badge_w > cell_w || badge_h > cell_h {
        return;
    }
    let bx = cell_x + pad;
    // A tile shorter than the badge plus its padding has no room left above
    // it; clamping keeps the subtraction from wrapping in debug builds.
    let by = (cell_y + cell_h).saturating_sub(badge_h).saturating_sub(pad);
    for y in 0..badge_h {
        let dy = by + y;
        if dy >= out.h {
            break;
        }
        for x in 0..badge_w {
            let dx = bx + x;
            if dx >= out.w {
                break;
            }
            blend_contact_badge(&mut out.px[dy * out.w + dx], [0.0, 0.0, 0.0, 0.72], 1.0);
        }
    }
    let text_x = bx + pad;
    let text_y = by + pad;
    for (char_index, ch) in label.bytes().enumerate() {
        let digit = (ch - b'0') as usize;
        if digit >= 10 {
            continue;
        }
        let rows = CONTACT_DIGIT_ROWS[digit];
        let origin_x = text_x + char_index * (glyph_w + spacing);
        for gy in 0..5 {
            let row = rows[gy];
            for gx in 0..3 {
                if row & (0b100 >> gx) == 0 {
                    continue;
                }
                for sy in 0..scale {
                    let dy = text_y + gy * scale + sy;
                    if dy >= out.h {
                        break;
                    }
                    for sx in 0..scale {
                        let dx = origin_x + gx * scale + sx;
                        if dx >= out.w {
                            break;
                        }
                        blend_contact_badge(&mut out.px[dy * out.w + dx], [1.0, 1.0, 1.0, 1.0], 1.0);
                    }
                }
            }
        }
    }
}

thread_local! {
    /// A 63-tile AOV sheet redraws the same channel names on every frame.
    /// Cache the rasterised badge per label and cell width to keep scrubbing
    /// responsive; the cache is per thread because `Font` is not `Sync`.
    static CONTACT_LABEL_CACHE: RefCell<HashMap<(String, usize), Image>> =
        RefCell::new(HashMap::new());
}

/// Tight bounds of the painted glyphs in a rendered label image.
fn contact_label_ink(img: &Image) -> Option<(usize, usize, usize, usize)> {
    let mut min_x = usize::MAX;
    let mut max_x = 0usize;
    let mut min_y = usize::MAX;
    let mut max_y = 0usize;
    for y in 0..img.h {
        for x in 0..img.w {
            if img.px[y * img.w + x][3] > 0.02 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if min_x == usize::MAX {
        None
    } else {
        Some((min_x, max_x, min_y, max_y))
    }
}

/// Rasterise a channel name once, cropped to its ink, shrinking the type until
/// it fits the cell. Returns `None` only for an empty/unrenderable label, in
/// which case the caller falls back to the numeric badge.
fn contact_label_bitmap(label: &str, cell_w: usize) -> Option<Image> {
    let key = (label.to_string(), cell_w);
    if let Some(cached) = CONTACT_LABEL_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Some(cached);
    }
    let max_w = cell_w.saturating_sub(16).max(8);
    let mut size = 18.0_f32;
    let mut cropped = None;
    for _ in 0..5 {
        let img = super::text::render(
            max_w,
            32,
            label,
            0,
            "",
            size,
            0.0,
            0.0,
            1.0,
            [1.0, 1.0, 1.0, 1.0],
            [0.0, 0.80],
            0,
            24.0,
            0,
            0,
            0,
            false,
            false,
            0.0,
        );
        if let Some((min_x, max_x, min_y, max_y)) = contact_label_ink(&img) {
            if max_x - min_x + 1 <= max_w {
                let w = max_x - min_x + 1;
                let h = max_y - min_y + 1;
                let mut tight = Image::new(w, h);
                for y in 0..h {
                    for x in 0..w {
                        tight.px[y * w + x] = img.px[(min_y + y) * img.w + min_x + x];
                    }
                }
                cropped = Some(tight);
                break;
            }
        }
        size *= 0.78;
    }
    let bitmap = cropped?;
    CONTACT_LABEL_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(key, bitmap.clone());
    });
    Some(bitmap)
}

/// Draw the channel name in the lower-left corner of a tile. Sheets built
/// without labels keep the historical one-based input number.
fn draw_contact_label(
    out: &mut Image,
    cell_x: usize,
    cell_y: usize,
    cell_w: usize,
    cell_h: usize,
    label: Option<&str>,
    index: usize,
) {
    let name = label.map(str::trim).filter(|s| !s.is_empty());
    let Some(name) = name else {
        draw_contact_index(out, cell_x, cell_y, cell_w, cell_h, index);
        return;
    };
    let Some(bitmap) = contact_label_bitmap(name, cell_w) else {
        draw_contact_index(out, cell_x, cell_y, cell_w, cell_h, index);
        return;
    };
    let pad = (cell_w as f32 * 0.012).clamp(3.0, 8.0) as usize;
    let badge_w = bitmap.w.saturating_add(pad * 2).min(cell_w);
    let badge_h = bitmap.h.saturating_add(pad * 2).min(cell_h);
    // The label must fit the tile with its padding; clamping it to the cell
    // would crop the glyphs, so fall back to the numeric badge instead.
    if badge_w <= 2 || badge_h <= 2 || badge_h < bitmap.h || badge_w < bitmap.w {
        draw_contact_index(out, cell_x, cell_y, cell_w, cell_h, index);
        return;
    }
    let bx = cell_x + pad;
    // A tile shorter than the badge plus its padding has no room left above
    // it; clamping keeps the subtraction from wrapping in debug builds.
    let by = (cell_y + cell_h).saturating_sub(badge_h).saturating_sub(pad);
    for y in 0..badge_h {
        let dy = by + y;
        if dy >= out.h {
            break;
        }
        for x in 0..badge_w {
            let dx = bx + x;
            if dx >= out.w {
                break;
            }
            blend_contact_badge(&mut out.px[dy * out.w + dx], [0.0, 0.0, 0.0, 0.72], 1.0);
        }
    }
    let ox = bx + pad;
    let oy = by + (badge_h - bitmap.h) / 2;
    for y in 0..bitmap.h {
        let dy = oy + y;
        if dy >= out.h {
            break;
        }
        for x in 0..bitmap.w {
            let dx = ox + x;
            if dx >= out.w {
                break;
            }
            // `text::render` pixels are already premultiplied.
            let src = bitmap.px[y * bitmap.w + x];
            let a = src[3].clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let dst = &mut out.px[dy * out.w + dx];
            for c in 0..3 {
                dst[c] = src[c] + dst[c] * (1.0 - a);
            }
            dst[3] = a + dst[3] * (1.0 - a);
        }
    }
}

/// Tile images into a contact sheet, numbering each input in the lower-left
/// corner of its cell. `row_order` and `col_order` choose whether the first
/// input starts at the top/bottom or left/right.
pub fn contact_sheet(
    images: &[Image],
    width: usize,
    height: usize,
    columns: usize,
    rows: usize,
    gap: usize,
    center: bool,
    row_order: usize,
    col_order: usize,
) -> Image {
    contact_sheet_with_labels(
        images,
        width,
        height,
        columns,
        rows,
        gap,
        center,
        row_order,
        col_order,
        &[],
    )
}

/// Same tiling, with an optional channel name per tile. Missing or empty
/// labels fall back to the numbered badge, so manual sheets still read as
/// input-ordered grids.
#[allow(clippy::too_many_arguments)]
pub fn contact_sheet_with_labels(
    images: &[Image],
    width: usize,
    height: usize,
    columns: usize,
    rows: usize,
    gap: usize,
    center: bool,
    row_order: usize,
    col_order: usize,
    labels: &[String],
) -> Image {
    let width = width.max(1);
    let height = height.max(1);
    let columns = columns.clamp(1, width);
    let rows = rows.clamp(1, height);
    let gap = gap.min(width / (columns + 1)).min(height / (rows + 1));
    let cell_w = (width - gap * (columns + 1)) / columns;
    let cell_h = (height - gap * (rows + 1)) / rows;
    let mut out = Image::new(width, height);
    if cell_w == 0 || cell_h == 0 {
        return out;
    }
    for (index, image) in images.iter().enumerate() {
        if index >= columns * rows || image.w == 0 || image.h == 0 {
            continue;
        }
        let logical_row = index / columns;
        let logical_col = index % columns;
        let display_row = if row_order == 0 {
            logical_row
        } else {
            rows - 1 - logical_row
        };
        let display_col = if col_order == 0 {
            logical_col
        } else {
            columns - 1 - logical_col
        };
        let scale = (cell_w as f32 / image.w as f32).min(cell_h as f32 / image.h as f32);
        let dw = ((image.w as f32 * scale).round() as usize).clamp(1, cell_w);
        let dh = ((image.h as f32 * scale).round() as usize).clamp(1, cell_h);
        let tile = if dw == image.w && dh == image.h {
            image.clone()
        } else {
            image.resized(dw, dh)
        };
        let cx = gap + display_col * (cell_w + gap);
        let cy = gap + display_row * (cell_h + gap);
        let ox = if center { cx + (cell_w - dw) / 2 } else { cx };
        let oy = if center { cy + (cell_h - dh) / 2 } else { cy };
        for y in 0..dh {
            let dy = oy + y;
            if dy >= height {
                break;
            }
            for x in 0..dw {
                let dx = ox + x;
                if dx >= width {
                    break;
                }
                out.px[dy * width + dx] = tile.px[y * dw + x];
            }
        }
        let label = labels.get(index).map(String::as_str);
        draw_contact_label(&mut out, cx, cy, cell_w, cell_h, label, index);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wipe_compare_splits_a_and_b() {
        let a = Image::filled(4, 1, [1.0, 0.0, 0.0, 1.0]);
        let b = Image::filled(4, 1, [0.0, 0.0, 1.0, 1.0]);
        let mid = wipe_compare(&a, &b, 0.5);
        assert_eq!(mid.pixel_at(1, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(mid.pixel_at(2, 0), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(wipe_compare(&a, &b, 0.0).pixel_at(0, 0), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(wipe_compare(&a, &b, 1.0).pixel_at(3, 0), [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn ramp_uses_editable_endpoints() {
        let a = [1.0, 0.0, 0.0, 1.0];
        let b = [0.0, 0.0, 1.0, 1.0];
        let img = ramp(8, 2, a, b, [0.0, 0.5], [1.0, 0.5]);
        assert!(img.pixel_at(0, 0)[0] > 0.9);
        assert!(img.pixel_at(7, 0)[2] > 0.9);
        assert!(img.pixel_at(4, 0)[0] > 0.3 && img.pixel_at(4, 0)[0] < 0.7);
    }

    #[test]
    fn mask_shape_rect_feathers_outward() {
        let rect = vec![
            MaskPoint::new([0.25, 0.25], 0.0),
            MaskPoint::new([0.75, 0.75], 0.0),
        ];
        let img = mask_shape(64, 64, 1, 8.0, false, &rect);
        assert!(img.pixel_at(32, 32)[3] > 0.9);
        assert!(img.pixel_at(16, 32)[3] > 0.9, "spline boundary stays opaque");
        let edge = img.pixel_at(12, 32)[3];
        assert!(edge > 0.2 && edge < 0.8, "outer feather should be partial, got {}", edge);
        assert!(img.pixel_at(8, 32)[3] < 0.1);
    }

    #[test]
    fn mask_shape_rectangle_follows_rotated_points() {
        // A 45-degree square becomes a diamond. Rebuilding an axis-aligned box
        // from the top and bottom tips used to fill the corners of that box.
        let (sin, cos) = 45.0_f32.to_radians().sin_cos();
        let rotate = |p: [f32; 2]| {
            let dx = p[0] - 0.5;
            let dy = p[1] - 0.5;
            [0.5 + dx * cos - dy * sin, 0.5 + dx * sin + dy * cos]
        };
        let rect: Vec<MaskPoint> = [
            [0.25, 0.25],
            [0.75, 0.25],
            [0.75, 0.75],
            [0.25, 0.75],
        ]
        .iter()
        .map(|p| MaskPoint::linear(rotate(*p), 0.0))
        .collect();

        let img = mask_shape(64, 64, 1, 0.0, false, &rect);
        assert!(img.pixel_at(32, 13)[3] > 0.9, "the rotated top tip stays opaque");
        assert!(img.pixel_at(44, 19)[3] < 0.1, "the old axis-aligned box filled this corner");
        assert!(img.pixel_at(32, 32)[3] > 0.9);
    }

    #[test]
    fn mask_shape_ellipse_follows_rotated_scaled_points() {
        // Scale x by 1.8 and y by 0.6, then rotate 45 degrees. The long axis
        // must stay along the rotation; the old two-point reconstruction made
        // an unrelated axis-aligned ellipse centred between two tips.
        let (sin, cos) = 45.0_f32.to_radians().sin_cos();
        let transform = |p: [f32; 2]| {
            let x = (p[0] - 0.5) * 1.8;
            let y = (p[1] - 0.5) * 0.6;
            [0.5 + x * cos - y * sin, 0.5 + x * sin + y * cos]
        };
        let ellipse: Vec<MaskPoint> = (0..8)
            .map(|i| {
                let a = (i as f32 / 8.0) * std::f32::consts::TAU;
                MaskPoint::new(transform([0.5 + a.cos() * 0.25, 0.5 + a.sin() * 0.25]), 0.0)
            })
            .collect();

        let img = mask_shape(64, 64, 2, 0.0, false, &ellipse);
        assert!(img.pixel_at(32, 32)[3] > 0.9);
        assert!(img.pixel_at(49, 49)[3] > 0.9, "the long rotated axis must stay covered");
        assert!(img.pixel_at(11, 52)[3] < 0.1, "the short axis must not stretch to the long radius");
    }

    #[test]
    fn bounded_mask_matches_full_frame_raster() {
        fn check(shape: usize, softness: f32, invert: bool, points: Vec<MaskPoint>) {
            let (w, h) = (64, 64);
            let full = mask_shape(w, h, shape, softness, invert, &points);
            let bounds = mask_shape_bounds(w, h, shape, softness, invert, &points).unwrap();
            let local = mask_shape_bounded(w, h, bounds, shape, softness, invert, &points);
            for y in 0..h {
                for x in 0..w {
                    let expected = full.pixel_at(x, y)[3];
                    let actual = if x >= bounds.x
                        && y >= bounds.y
                        && x < bounds.x + bounds.w
                        && y < bounds.y + bounds.h
                    {
                        local.pixel_at(x - bounds.x, y - bounds.y)[3]
                    } else {
                        0.0
                    };
                    assert!(
                        (expected - actual).abs() < 1.0e-5,
                        "shape {shape} pixel ({x},{y}) bounds {:?}: {expected} != {actual}", bounds
                    );
                }
            }
        }

        let small_rect = vec![
            MaskPoint::new([0.42, 0.42], 0.0),
            MaskPoint::new([0.58, 0.58], 0.0),
        ];
        check(1, 6.0, false, small_rect.clone());
        check(1, 6.0, true, small_rect);

        let spline = vec![
            MaskPoint::linear([0.42, 0.42], 0.0),
            MaskPoint::linear([0.58, 0.42], 0.0),
            MaskPoint::linear([0.58, 0.58], 0.0),
            MaskPoint::linear([0.42, 0.58], 0.0),
        ];
        check(0, 4.0, false, spline.clone());
        check(0, 0.0, false, spline);

        let bounds = mask_shape_bounds(64, 64, 1, 6.0, false, &[
            MaskPoint::new([0.42, 0.42], 0.0),
            MaskPoint::new([0.58, 0.58], 0.0),
        ])
        .unwrap();
        assert!(
            bounds.w * bounds.h < 64 * 64 / 2,
            "a small shape must rasterise less than half the frame"
        );
    }

    #[test]
    fn mask_shape_spline_is_smooth() {
        let pts = vec![
            MaskPoint::new([0.25, 0.25], 0.0),
            MaskPoint::new([0.75, 0.25], 0.0),
            MaskPoint::new([0.75, 0.75], 0.0),
            MaskPoint::new([0.25, 0.75], 0.0),
        ];
        let path = mask_path(&pts, 12);
        assert_eq!(path.len(), 4 * 12 + 1);
        assert_eq!(path.first(), path.last());
        assert!(path[6][1] < 0.25, "auto handles should round the top edge");

        let img = mask_shape(64, 64, 0, 4.0, false, &pts);
        assert!(img.pixel_at(32, 20)[3] > 0.9);
        assert!(img.pixel_at(32, 10)[3] > 0.2 && img.pixel_at(32, 10)[3] < 0.9);
        assert!(img.pixel_at(32, 4)[3] < 0.1);
    }

    #[test]
    fn spline_point_feather_extends_the_boundary_locally() {
        let pts = vec![
            MaskPoint::new([0.25, 0.25], 0.15),
            MaskPoint::new([0.75, 0.25], 0.15),
            MaskPoint::new([0.75, 0.75], 0.0),
            MaskPoint::new([0.25, 0.75], 0.0),
        ];
        let img = mask_shape(64, 64, 0, 0.0, false, &pts);
        assert!(img.pixel_at(32, 8)[3] > 0.3, "local feather should extend the top edge");
        assert!(img.pixel_at(32, 56)[3] < 0.1);
    }

    #[test]
    fn key_mix_tolerates_smaller_b_and_matte() {
        let a = Image::filled(2, 2, [1.0, 0.0, 0.0, 1.0]);
        let b = Image::filled(1, 1, [0.0, 0.0, 1.0, 1.0]);
        let matte = Image::filled(1, 1, [0.0, 0.0, 0.0, 1.0]);

        let out = key_mix(&a, &b, &matte, 0.5);

        assert_eq!(out.w, 2);
        assert_eq!(out.h, 2);

        // Only the pixel covered by the 1x1 B image blends; the rest sample
        // transparent instead of panicking on an out-of-bounds index.
        let p = out.pixel_at(0, 0);
        assert!((p[0] - 0.5).abs() < 1e-6, "unexpected red: {:?}", p);
        assert!(p[1].abs() < 1e-6, "unexpected green: {:?}", p);
        assert!((p[2] - 0.5).abs() < 1e-6, "unexpected blue: {:?}", p);
        assert!((p[3] - 1.0).abs() < 1e-6, "unexpected alpha: {:?}", p);
        for (x, y) in [(1, 0), (0, 1), (1, 1)] {
            assert!(out.pixel_at(x, y)[3].abs() < 1e-6);
        }
    }

    #[test]
    fn key_mix_outside_input_is_transparent() {
        let a = Image::filled(2, 2, [1.0, 0.0, 0.0, 1.0]);
        let b = Image::new(1, 1);
        let matte = Image::new(2, 2);

        let out = key_mix(&a, &b, &matte, 1.0);

        assert!(out.px.iter().all(|p| p[3].abs() < 1e-6));
    }

    #[test]
    fn merge_is_opaque_for_opaque_inputs() {
        let fg = Image::filled(2, 2, [1.0, 0.0, 0.0, 1.0]);
        let bg = Image::filled(2, 2, [0.0, 0.0, 1.0, 1.0]);
        let out = merge(&fg, &bg, 1.0, 0);
        assert_eq!(out.px[0], [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn merge_blend_modes_on_opaque_inputs() {
        let fg = Image::filled(1, 1, [1.0, 0.0, 0.0, 1.0]);
        let bg = Image::filled(1, 1, [0.0, 1.0, 0.0, 1.0]);

        let multiply = merge(&fg, &bg, 1.0, 7);
        assert_eq!(multiply.pixel_at(0, 0), [0.0, 0.0, 0.0, 1.0]);

        let screen = merge(&fg, &bg, 1.0, 8);
        assert_eq!(screen.pixel_at(0, 0), [1.0, 1.0, 0.0, 1.0]);

        let difference = merge(&fg, &bg, 1.0, 12);
        assert_eq!(difference.pixel_at(0, 0), [1.0, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn merge_porter_duff_modes() {
        let fg = Image::filled(1, 1, [0.5, 0.0, 0.0, 0.5]);
        let bg = Image::filled(1, 1, [0.0, 0.0, 1.0, 1.0]);

        let in_mode = merge(&fg, &bg, 1.0, 1);
        assert_eq!(in_mode.pixel_at(0, 0), [0.5, 0.0, 0.0, 0.5]);

        let out_mode = merge(&fg, &bg, 1.0, 2);
        assert_eq!(out_mode.pixel_at(0, 0), [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn merge_preserves_hdr_and_signed_rgb() {
        let fg = Image::filled(1, 1, [2.0, 0.5, -0.2, 0.25]);
        let clear = Image::new(1, 1);

        let over = merge(&fg, &clear, 1.0, 0);
        assert!(
            near(over.pixel_at(0, 0), [2.0, 0.5, -0.2, 0.25]),
            "Over must keep scene-linear RGB instead of clamping it to alpha: {:?}",
            over.pixel_at(0, 0)
        );

        let emission = Image::filled(1, 1, [0.5, 0.0, 0.0, 0.0]);
        let over_emission = merge(&emission, &clear, 1.0, 0);
        assert!(
            near(over_emission.pixel_at(0, 0), [0.5, 0.0, 0.0, 0.0]),
            "additive emission at zero alpha must survive Over: {:?}",
            over_emission.pixel_at(0, 0)
        );
        let plus_emission = merge(&emission, &clear, 1.0, 5);
        assert!(
            near(plus_emission.pixel_at(0, 0), [0.5, 0.0, 0.0, 0.0]),
            "additive emission at zero alpha must survive Plus: {:?}",
            plus_emission.pixel_at(0, 0)
        );
    }

    #[test]
    fn merge_clamps_alpha_but_not_hdr_rgb_in_plus() {
        let fg = Image::filled(1, 1, [2.0, 0.0, 0.0, 0.75]);
        let bg = Image::filled(1, 1, [0.5, 0.0, 0.0, 0.75]);

        let out = merge(&fg, &bg, 1.0, 5);
        assert!(
            near(out.pixel_at(0, 0), [2.5, 0.0, 0.0, 1.0]),
            "Plus must clamp alpha to 1 while preserving the RGB sum: {:?}",
            out.pixel_at(0, 0)
        );
    }

    #[test]
    fn transform2d_combines_translation_scale_and_rotation() {
        let mut img = Image::new(32, 32);
        for y in 0..32 {
            for x in 0..32 {
                img.px[y * 32 + x] = [x as f32 / 31.0, y as f32 / 31.0, 0.0, 1.0];
            }
        }
        // With identity scale/rotation the combined transform must be the
        // original translation exactly.
        let moved = transform2d(&img, 3.0, 2.0, 1.0, 1.0, 0.0, 0.5, 0.5, false);
        for (x, y) in [(4, 5), (12, 18), (30, 29)] {
            assert_eq!(moved.pixel_at(x, y), img.pixel_at(x - 3, y - 2));
        }
        // Doubling around the centre puts source (16,16) at output (24,16)
        // after the same 8 px translation.
        let scaled = transform2d(&img, 8.0, 0.0, 2.0, 2.0, 0.0, 0.5, 0.5, false);
        let src = img.pixel_at(16, 16);
        let dst = scaled.pixel_at(24, 16);
        assert!(
            (dst[0] - src[0]).abs() < 1e-6 && (dst[1] - src[1]).abs() < 1e-6,
            "src {:?} dst {:?}",
            src,
            dst
        );
    }

    #[test]
    fn zero_radius_blur_is_a_copy() {
        let img = Image::filled(2, 2, [0.2, 0.4, 0.6, 1.0]);
        let out = blur(&img, 0.0, 3);
        assert_eq!(out.px, img.px);
    }

    #[test]
    fn normalize_depth_maps_min_max_to_zero_one() {
        let mut img = Image::new(4, 1);
        for (x, v) in [1.0_f32, 2.0, 4.0, 8.0].iter().enumerate() {
            img.px[x] = [*v, 0.0, 0.0, 1.0];
        }
        // 1 is the Red entry in DEPTH_SOURCE_OPTIONS.
        let out = normalize_depth(&img, 1, 10000.0);
        assert_eq!(out.pixel_at(0, 0), [0.0, 0.0, 0.0, 1.0]);
        assert!((out.pixel_at(1, 0)[0] - 1.0 / 7.0).abs() < 1.0e-6);
        assert!((out.pixel_at(2, 0)[0] - 3.0 / 7.0).abs() < 1.0e-6);
        assert_eq!(out.pixel_at(3, 0), [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn normalize_depth_ignores_values_outside_the_bounded_range() {
        let mut img = Image::new(4, 1);
        for (x, v) in [1.0_f32, 2.0, 50_000.0, 100_000.0].iter().enumerate() {
            img.px[x] = [*v, 0.0, 0.0, 1.0];
        }
        let out = normalize_depth(&img, 1, 10.0);
        assert_eq!(out.pixel_at(0, 0), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(out.pixel_at(1, 0), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(out.pixel_at(3, 0), [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn normalize_depth_reads_a_named_z_sidecar_channel() {
        let mut img = Image::new(4, 1);
        img.px.fill([0.0, 0.0, 0.0, 1.0]);
        img.channels
            .insert("Depth".into(), vec![5.0, 10.0, 15.0, 20.0]);
        let out = normalize_depth(&img, crate::engine::DEPTH_SOURCE_Z_PASS, 10000.0);
        assert_eq!(out.pixel_at(0, 0), [0.0, 0.0, 0.0, 1.0]);
        assert!((out.pixel_at(1, 0)[0] - 1.0 / 3.0).abs() < 1.0e-6);
        assert!((out.pixel_at(2, 0)[0] - 2.0 / 3.0).abs() < 1.0e-6);
        assert_eq!(out.pixel_at(3, 0), [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn normalize_depth_flattens_a_constant_plate_to_zero() {
        let img = Image::filled(2, 2, [7.0, 0.0, 0.0, 1.0]);
        let out = normalize_depth(&img, 1, 10000.0);
        assert!(out.px.iter().all(|p| *p == [0.0, 0.0, 0.0, 1.0]));
    }

    fn near(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() < 1.0e-4)
    }

    fn horizontal_variance(img: &Image, x0: usize, x1: usize) -> f32 {
        let mut sum = 0.0;
        let mut sum_sq = 0.0;
        let mut count = 0usize;
        for y in 0..img.h {
            for x in x0..x1 {
                let v = img.pixel_at(x, y)[0];
                sum += v;
                sum_sq += v * v;
                count += 1;
            }
        }
        let mean = sum / count as f32;
        (sum_sq / count as f32 - mean * mean).max(0.0)
    }

    fn striped_image(w: usize, h: usize) -> Image {
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = if x % 2 == 0 { 1.0 } else { 0.0 };
                img.px[y * w + x] = [v, v, v, 1.0];
            }
        }
        img
    }

    #[test]
    fn crop_can_reformat_or_keep_the_original_format() {
        let mut src = Image::new(4, 4);
        for y in 0..4 {
            for x in 0..4 {
                src.px[y * 4 + x] = [x as f32, y as f32, 0.0, 1.0];
            }
        }

        let reframed = crop(&src, 1.0, 1.0, 0.0, 0.0, 0.0, true, true);
        assert_eq!((reframed.w, reframed.h), (3, 3));
        assert_eq!(reframed.pixel_at(0, 0), src.pixel_at(1, 1));

        let padded = crop(&src, 1.0, 1.0, 0.0, 0.0, 0.0, false, true);
        assert_eq!((padded.w, padded.h), (4, 4));
        assert_eq!(padded.pixel_at(0, 0), [0.0; 4]);
        assert_eq!(padded.pixel_at(1, 1), src.pixel_at(1, 1));

        let clamped = crop(&src, 100.0, 100.0, 100.0, 100.0, 0.0, true, true);
        assert_eq!((clamped.w, clamped.h), (1, 1));
        assert_eq!(clamped.pixel_at(0, 0), src.pixel_at(0, 0));
    }

    #[test]
    fn reformat_honours_box_width_fit_and_force() {
        let src = Image::filled(4, 2, [1.0, 0.0, 0.0, 1.0]);

        let boxed = reformat(&src, 1, 7, 3, false, true, true);
        assert_eq!((boxed.w, boxed.h), (7, 3));

        let by_width = reformat(&src, 2, 4, 4, false, true, true);
        assert_eq!((by_width.w, by_width.h), (4, 2));

        let fitted = reformat(&src, 4, 2, 8, false, true, true);
        assert_eq!((fitted.w, fitted.h), (2, 1));

        let forced = reformat(&src, 2, 6, 4, true, true, true);
        assert_eq!((forced.w, forced.h), (6, 4));
        assert_eq!(forced.pixel_at(0, 3), [0.0; 4]);
    }

    #[test]
    fn erode_and_dilate_change_only_alpha_not_rgb() {
        let mut src = Image::new(3, 3);
        src.px[4] = [0.2, 0.4, 0.6, 1.0];

        let dilated = erode(&src, 1, 1, true, 1, true, false, 1.0);
        assert!(dilated.px.iter().all(|p| near([p[3], p[3], p[3], p[3]], [1.0; 4])));
        assert!(near(dilated.pixel_at(1, 1), [0.2, 0.4, 0.6, 1.0]));
        assert!(near(dilated.pixel_at(0, 0), [0.0, 0.0, 0.0, 1.0]));

        let eroded = erode(&src, 1, 1, false, 1, true, false, 1.0);
        assert!(eroded.px.iter().all(|p| p[3].abs() < 1e-6));
        assert!(near(eroded.pixel_at(1, 1), [0.2, 0.4, 0.6, 0.0]));
        assert!(near(eroded.pixel_at(0, 0), [0.0; 4]));
    }

    #[test]
    fn unpremultiplied_alpha_morphology_preserves_straight_colour() {
        let mut src = Image::new(3, 3);
        for p in &mut src.px {
            *p = [0.1, 0.2, 0.3, 0.5];
        }
        src.px[4] = [0.2, 0.4, 0.6, 1.0];

        // Clamped boundary keeps the neighbours at alpha 0.5, so the centre
        // alpha shrinks from 1.0 to 0.5 while its colour should not brighten.
        let kept = erode(&src, 1, 1, false, 1, false, true, 1.0);
        assert!(near(kept.pixel_at(1, 1), [0.1, 0.2, 0.3, 0.5]));

        let literal = erode(&src, 1, 1, false, 1, false, false, 1.0);
        assert!(near(literal.pixel_at(1, 1), [0.2, 0.4, 0.6, 0.5]));
    }

    #[test]
    fn z_compose_selects_the_nearer_layer_and_treats_missing_as_far() {
        let fg = Image::filled(1, 1, [0.2, 0.0, 0.0, 1.0]);
        let bg = Image::filled(1, 1, [0.0, 0.0, 0.8, 1.0]);

        let near_front = z_compose(&fg, &bg, 3, false, 0.0, 1.0);
        assert!(near(near_front.pixel_at(0, 0), [0.2, 0.0, 0.0, 1.0]));
        let far_front = z_compose(&fg, &bg, 3, true, 0.0, 1.0);
        assert!(near(far_front.pixel_at(0, 0), [0.0, 0.0, 0.8, 1.0]));

        let missing = z_compose(&Image::new(1, 1), &bg, 3, false, 0.0, 1.0);
        assert!(near(missing.pixel_at(0, 0), [0.0, 0.0, 0.8, 1.0]));
    }

    #[test]
    fn z_compose_handles_a_foreground_smaller_than_the_output() {
        let fg = Image::filled(1, 1, [1.0, 0.0, 0.0, 1.0]);
        let bg = Image::filled(3, 2, [0.0, 0.0, 0.8, 1.0]);

        let out = z_compose(&fg, &bg, 3, false, 0.0, 1.0);

        assert!(near(out.pixel_at(0, 0), [1.0, 0.0, 0.0, 1.0]));
        for y in 0..out.h {
            for x in 0..out.w {
                if (x, y) != (0, 0) {
                    assert!(
                        near(out.pixel_at(x, y), [0.0, 0.0, 0.8, 1.0]),
                        "outside the foreground the background must remain: ({x},{y}) {:?}",
                        out.pixel_at(x, y)
                    );
                }
            }
        }
    }

    #[test]
    fn depth_value_reports_far_for_coordinates_outside_the_layer() {
        let mut z = Image::filled(1, 1, [0.2, 0.3, 0.4, 1.0]);
        assert_eq!(depth_value(&z, 3, 0, 0), 0.4);
        assert_eq!(depth_value(&z, 3, 1, 0), 1.0e6);
        assert_eq!(depth_value(&z, 3, 0, 1), 1.0e6);

        z.channels.insert("Z".into(), vec![0.2]);
        let selector = crate::engine::DEPTH_SOURCE_Z_PASS;
        assert_eq!(depth_value(&z, selector, 0, 0), 0.2);
        assert_eq!(depth_value(&z, selector, 1, 0), 1.0e6);
    }

    #[test]
    fn z_compose_reads_a_z_pass_sidecar_channel() {
        let mut fg = Image::filled(1, 1, [0.9, 0.0, 0.0, 1.0]);
        fg.channels.insert("Z".into(), vec![0.2]);
        let mut bg = Image::filled(1, 1, [0.0, 0.0, 0.1, 1.0]);
        bg.channels.insert("Z".into(), vec![0.8]);

        let out = z_compose(
            &fg,
            &bg,
            crate::engine::DEPTH_SOURCE_Z_PASS,
            false,
            0.0,
            1.0,
        );
        assert!(near(out.pixel_at(0, 0), [0.9, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn z_defocus_blurs_only_depth_regions_away_from_focus() {
        let src = striped_image(16, 8);
        let mut z = Image::filled(16, 8, [0.0, 0.0, 0.0, 1.0]);
        for y in 0..8 {
            for x in 8..16 {
                z.px[y * 16 + x][0] = 10.0;
            }
        }

        let out = z_defocus(&src, &z, 1, 0.0, 1.0, 3.0, 1.0, 1.0, false, 2, 1.0);
        let focused = horizontal_variance(&out, 0, 8);
        let blurred = horizontal_variance(&out, 8, 16);
        assert!(
            focused > blurred * 2.0,
            "focused detail should survive while far detail blurs: {focused} vs {blurred}"
        );
    }

    #[test]
    fn z_defocus_reads_named_z_pass_and_can_flip_depth_direction() {
        let src = striped_image(16, 8);
        let mut z = Image::new(16, 8);
        let mut depths = vec![0.0; 16 * 8];
        for y in 0..8 {
            for x in 8..16 {
                depths[y * 16 + x] = 10.0;
            }
        }
        z.channels.insert("Z".into(), depths);

        let selector = crate::engine::DEFOCUS_DEPTH_Z_PASS;
        let normal = z_defocus(&src, &z, selector, 0.0, 1.0, 3.0, 1.0, 1.0, false, 2, 1.0);
        assert!(horizontal_variance(&normal, 0, 8) > horizontal_variance(&normal, 8, 16));

        // With Far Is Front the focus plane moves to the far side of the depth
        // pass, so the opposite half is now out of focus.
        let inverted = z_defocus(&src, &z, selector, 10.0, 1.0, 3.0, 1.0, 1.0, true, 2, 1.0);
        assert!(horizontal_variance(&inverted, 8, 16) > horizontal_variance(&inverted, 0, 8));
    }

    #[test]
    fn grade_is_identity_by_default_and_applies_gamma() {
        let src = Image::filled(1, 1, [0.25, 0.5, 1.0, 1.0]);
        let black = [0.0; 4];
        let white = [1.0; 4];
        let lift = [0.0; 4];
        let gain = [1.0; 4];
        let multiply = [1.0; 4];
        let offset = [0.0; 4];

        let identity = grade(
            &src, black, white, lift, gain, multiply, offset, [1.0; 4], false, true, false, 1.0,
        );
        assert!(near(identity.pixel_at(0, 0), src.pixel_at(0, 0)));

        let gamma = [2.0, 2.0, 2.0, 1.0];
        let lifted = grade(&src, black, white, lift, gain, multiply, offset, gamma, false, true, false, 1.0);
        let p = lifted.pixel_at(0, 0);
        assert!((p[0] - 0.5).abs() < 1.0e-4, "{:?}", p);
        assert!((p[1] - 0.5f32.sqrt()).abs() < 1.0e-4, "{:?}", p);
    }

    #[test]
    fn premult_and_unpremult_use_alpha_by_default() {
        let src = Image::filled(1, 1, [0.2, 0.4, 0.6, 0.5]);
        let premultiplied = premultiply_by(&src, 0, false);
        assert!(near(premultiplied.pixel_at(0, 0), [0.1, 0.2, 0.3, 0.5]));
        let straight = unpremultiply_by(&premultiplied, 0, false);
        assert!(near(straight.pixel_at(0, 0), src.pixel_at(0, 0)));

        let by_red = premultiply_by(&Image::filled(1, 1, [0.2, 0.4, 0.6, 1.0]), 1, false);
        assert!(near(by_red.pixel_at(0, 0), [0.04, 0.08, 0.12, 1.0]));
    }

    #[test]
    fn premult_nodes_can_change_state_without_touching_pixels() {
        let src = Image::filled(1, 1, [0.5, 0.25, 0.0, 0.0])
            .with_alpha_state(AlphaState::Straight);

        let declared = premultiply_state(&src, 4, false);
        assert_eq!(declared.alpha_state, AlphaState::Premultiplied);
        assert_eq!(declared.pixel_at(0, 0), src.pixel_at(0, 0));

        let declared_straight = unpremultiply_state(&declared, 4, false);
        assert_eq!(declared_straight.alpha_state, AlphaState::Straight);
        assert_eq!(declared_straight.pixel_at(0, 0), src.pixel_at(0, 0));
    }

    #[test]
    fn lightwrap_outputs_a_visible_alpha_halo() {
        let mut fg = Image::new(9, 9);
        fg.px[4 * 9 + 4] = [0.0, 0.0, 0.0, 1.0];
        let bg = Image::filled(9, 9, [0.8, 0.7, 0.6, 1.0]);

        let out = lightwrap(&fg, &bg, 3.0, 2.0, 2.0, 1.0, 1.0, false);
        let center = out.pixel_at(4, 4);
        assert!(center[3] > 0.9, "foreground centre lost: {:?}", center);
        let halo = out.pixel_at(4, 6);
        assert!(halo[3] > 0.05 && halo[0] > 0.0, "missing halo: {:?}", halo);
        let far = out.pixel_at(0, 0);
        assert!(
            far[3] < 0.2 && far[3] < halo[3],
            "halo fell off too slowly: far {:?}, halo {:?}",
            far,
            halo
        );
    }

    #[test]
    fn luma_mode_supports_the_natron_formulas() {
        let p = [1.0, 0.0, 0.0, 1.0];
        assert!(near([luma_mode(p, 0), 0.0, 0.0, 1.0], [0.2126, 0.0, 0.0, 1.0]));
        assert!(near([luma_mode(p, 1), 0.0, 0.0, 1.0], [0.2627, 0.0, 0.0, 1.0]));
        assert!(near([luma_mode(p, 5), 0.0, 0.0, 1.0], [1.0 / 3.0, 0.0, 0.0, 1.0]));
        assert!(near([luma_mode(p, 6), 0.0, 0.0, 1.0], [1.0, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn saturation_scales_around_luminance_and_clamps() {
        let src = Image::filled(1, 1, [0.8, 0.2, 0.2, 1.0]);
        let grey = saturation(&src, 0.0, 0, true, false, false, 1.0);
        let g = grey.pixel_at(0, 0);
        assert!(near(g, [g[0], g[0], g[0], 1.0]));
        assert!((g[0] - 0.32756).abs() < 1.0e-3, "{:?}", g);

        let average_grey = saturation(&src, 0.0, 5, true, false, false, 1.0);
        assert!(near(average_grey.pixel_at(0, 0), [0.4, 0.4, 0.4, 1.0]));

        let boosted = saturation(&src, 2.0, 0, true, true, false, 1.0);
        let b = boosted.pixel_at(0, 0);
        assert!(b[0] <= 1.0 && b[1] >= 0.0 && b[2] >= 0.0, "{:?}", b);
    }

    #[test]
    fn adjust_hsv_keeps_value_above_one_for_hdr() {
        let src = Image::filled(1, 1, [0.5, 0.25, 0.25, 1.0]);
        let boosted = adjust_hsv(&src, 0.0, 0.0, 1.5);
        let p = boosted.pixel_at(0, 0);
        assert!(near(p, [1.25, 0.625, 0.625, 1.0]), "{:?}", p);
    }

    #[test]
    fn adjust_hsv_has_no_high_value_clamp() {
        let src = Image::filled(1, 1, [0.5, 0.25, 0.25, 1.0]);
        let boosted = adjust_hsv(&src, 0.0, 0.0, 12.0);
        let p = boosted.pixel_at(0, 0);
        assert!(near(p, [6.5, 3.25, 3.25, 1.0]), "{:?}", p);
    }
    #[test]
    fn spline_feather_height_blends_between_handles() {
        // Two straight top segments: the first runs from a wide local falloff
        // to none, the second stays at none. Averaging per segment used to cut
        // the feather abruptly where they meet.
        let mut p0 = MaskPoint::new([0.2, 0.3], 0.15);
        p0.in_handle = [-0.05, 0.05];
        p0.out_handle = [0.05, 0.0];
        let mut p1 = MaskPoint::new([0.5, 0.3], 0.0);
        p1.in_handle = [-0.05, 0.0];
        p1.out_handle = [0.05, 0.0];
        let mut p2 = MaskPoint::new([0.8, 0.3], 0.0);
        p2.in_handle = [-0.05, 0.0];
        p2.out_handle = [0.0, 0.05];
        let pts = vec![
            p0,
            p1,
            p2,
            MaskPoint::new([0.8, 0.8], 0.0),
            MaskPoint::new([0.2, 0.8], 0.0),
        ];

        let img = mask_shape(128, 128, 0, 0.0, false, &pts);
        let mut biggest_step = 0.0_f32;
        for x in 27..100 {
            let a = img.pixel_at(x, 32)[3];
            let b = img.pixel_at(x + 1, 32)[3];
            biggest_step = biggest_step.max((a - b).abs());
        }
        assert!(
            biggest_step < 0.12,
            "feather height should blend across the handle, biggest step {}",
            biggest_step
        );
        assert!(
            img.pixel_at(28, 32)[3] > 0.2,
            "wide point should still extend the feather"
        );
    }

    #[test]
    fn noise_is_static_and_responsive_to_its_parameters() {
        let a = noise(12, 12, 4.0, 3, 7, true);
        let b = noise(12, 12, 4.0, 3, 7, true);
        assert_eq!(a.px, b.px, "the same parameters must give the same pattern");

        let different_scale = noise(12, 12, 8.0, 3, 7, true);
        let different_seed = noise(12, 12, 4.0, 3, 8, true);
        assert_ne!(a.px, different_scale.px);
        assert_ne!(a.px, different_seed.px);
        assert!(value_noise_3d(0.3, 0.7, 0.0, 7).is_finite());
    }
    #[test]
    fn contact_sheet_tiles_inputs_in_selected_order() {
        let red = Image::filled(4, 2, [1.0, 0.0, 0.0, 1.0]);
        let green = Image::filled(4, 2, [0.0, 1.0, 0.0, 1.0]);
        let inputs = [red, green];
        let sheet = contact_sheet(&inputs, 16, 8, 2, 1, 0, false, 0, 0);
        assert_eq!(sheet.pixel_at(0, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(sheet.pixel_at(8, 0), [0.0, 1.0, 0.0, 1.0]);

        let reversed = contact_sheet(&inputs, 16, 8, 2, 1, 0, false, 0, 1);
        assert_eq!(reversed.pixel_at(0, 0), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(reversed.pixel_at(8, 0), [1.0, 0.0, 0.0, 1.0]);

        let bottom_first = contact_sheet(&inputs, 8, 16, 1, 2, 0, false, 1, 0);
        assert_eq!(bottom_first.pixel_at(0, 8), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(bottom_first.pixel_at(0, 0), [0.0, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn contact_sheet_numbers_each_tile_in_the_lower_left() {
        let red = Image::filled(32, 32, [1.0, 0.0, 0.0, 1.0]);
        let green = Image::filled(32, 32, [0.0, 1.0, 0.0, 1.0]);
        let sheet = contact_sheet(&[red, green], 64, 32, 2, 1, 0, false, 0, 0);

        let mut white_in_left = 0;
        let mut white_in_right = 0;
        for y in 16..32 {
            for x in 0..16 {
                let p = sheet.pixel_at(x, y);
                if p[1] > 0.9 && p[2] > 0.9 {
                    white_in_left += 1;
                }
                let p = sheet.pixel_at(x + 32, y);
                if p[0] > 0.9 && p[2] > 0.9 {
                    white_in_right += 1;
                }
            }
        }
        assert!(white_in_left > 0, "input 1 must be drawn on the first tile");
        assert!(white_in_right > 0, "input 2 must be drawn on the second tile");

        // The badge belongs at the bottom of each cell, not over the image
        // content the AOV tiling test samples at the top.
        assert_eq!(sheet.pixel_at(0, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(sheet.pixel_at(32, 0), [0.0, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn contact_sheet_draws_channel_names_instead_of_numbers() {
        let fill = Image::filled(32, 32, [0.1, 0.1, 0.1, 1.0]);
        let images = [fill.clone(), fill];
        let numbered = contact_sheet(&images, 64, 32, 2, 1, 0, false, 0, 0);
        let named = contact_sheet_with_labels(
            &images,
            64,
            32,
            2,
            1,
            0,
            false,
            0,
            0,
            &["Depth".to_string(), "Normal".to_string()],
        );
        let mut glyph_pixels = 0;
        let mut differing = 0;
        for y in 4..32 {
            for x in 0..64 {
                let a = numbered.pixel_at(x, y);
                let b = named.pixel_at(x, y);
                if b[0] > 0.9 && b[1] > 0.9 && b[2] > 0.9 {
                    glyph_pixels += 1;
                }
                if (a[0] - b[0]).abs() > 0.01 || (a[1] - b[1]).abs() > 0.01 {
                    differing += 1;
                }
            }
        }
        assert!(glyph_pixels > 0, "channel names must paint visible glyphs");
        assert!(differing > 0, "named badges must differ from numbered badges");
    }

    #[test]
    fn chroma_key_keeps_neutral_and_dark_subject_while_removing_screen() {
        // Values sampled from Comps/ChromaKey.noda: green screen, white shirt,
        // shadowed skin and a neutral grey patch.
        let mut src = Image::new(4, 1).with_alpha_state(AlphaState::Opaque);
        src.px[0] = [0.11, 0.37, 0.04, 1.0];
        src.px[1] = [0.51, 0.38, 0.30, 1.0];
        src.px[2] = [0.09, 0.07, 0.03, 1.0];
        src.px[3] = [0.20, 0.20, 0.20, 1.0];

        let out = chroma_key(&src, [0.05, 0.45, 0.05, 1.0], 0.25, 0.15, 0.5);
        assert_eq!(out.alpha_state, AlphaState::Premultiplied);
        assert!(
            out.pixel_at(0, 0)[3] < 0.05,
            "green screen must key out: {:?}",
            out.pixel_at(0, 0)
        );
        for x in 1..4 {
            assert!(
                out.pixel_at(x, 0)[3] > 0.9,
                "subject pixel {x} must stay opaque: {:?}",
                out.pixel_at(x, 0)
            );
        }
        let shirt = out.pixel_at(1, 0);
        assert!(
            (shirt[0] - 0.51).abs() < 0.02,
            "shirt colour must be premultiplied by its matte: {:?}",
            shirt
        );
    }

    #[test]
    fn keyers_declare_their_output_alpha_state() {
        let opaque = Image::filled(1, 1, [0.1, 0.8, 0.1, 1.0])
            .with_alpha_state(AlphaState::Opaque);

        let luma = luma_key(&opaque, 0.0, 0.5, false, true);
        assert_eq!(luma.alpha_state, AlphaState::Premultiplied);
        let luma_straight = luma_key(&opaque, 0.0, 0.5, false, false);
        assert_eq!(luma_straight.alpha_state, AlphaState::Straight);

        let diff = diff_key(&opaque, &opaque, 4.0, false, true);
        assert_eq!(diff.alpha_state, AlphaState::Premultiplied);

        let chroma = chroma_key(&opaque, [0.05, 0.45, 0.05, 1.0], 0.25, 0.15, 0.5);
        assert_eq!(chroma.alpha_state, AlphaState::Premultiplied);
    }
}
