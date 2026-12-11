//! Native film-emulation operator and `.cube` LUT reader.

use super::{depth_map, ops, Image};
use rayon::prelude::*;
use std::fs;

/// Controls for the FilmLook node. Distances such as gate weave and dust size
/// are in output pixels; all other amounts are 0..1 unless noted.
#[derive(Clone, Debug)]
pub struct FilmLookParams {
    pub grain_amount: f32,
    pub grain_size: f32,
    pub grain_color: [f32; 4],
    pub grain_seed: i32,
    pub grain_tone_response: f32,
    pub halation_amount: f32,
    pub halation_size: f32,
    pub halation_threshold: f32,
    pub halation_color: [f32; 4],
    pub bleach: f32,
    pub gate_amount: f32,
    pub gate_speed: f32,
    pub gate_seed: i32,
    pub vignette_amount: f32,
    pub vignette_size: f32,
    pub vignette_softness: f32,
    pub vignette_aspect: f32,
    pub dust_amount: f32,
    pub dust_size: f32,
    pub dust_seed: i32,
    pub tint: [f32; 4],
    pub tint_strength: f32,
    pub lut_enable: bool,
    pub lut_file: String,
    pub lut_mix: f32,
    pub mix: f32,
    pub frame: f32,
}

impl Default for FilmLookParams {
    fn default() -> Self {
        Self {
            grain_amount: 0.08,
            grain_size: 1.0,
            grain_color: [1.0, 1.0, 1.0, 1.0],
            grain_seed: 7,
            grain_tone_response: 0.35,
            halation_amount: 0.25,
            halation_size: 12.0,
            halation_threshold: 0.65,
            halation_color: [1.0, 0.28, 0.12, 1.0],
            bleach: 0.0,
            gate_amount: 0.0,
            gate_speed: 1.0,
            gate_seed: 3,
            vignette_amount: 0.25,
            vignette_size: 0.55,
            vignette_softness: 0.35,
            vignette_aspect: 1.0,
            dust_amount: 0.0,
            dust_size: 3.0,
            dust_seed: 11,
            tint: [1.0, 1.0, 1.0, 1.0],
            tint_strength: 0.0,
            lut_enable: false,
            lut_file: String::new(),
            lut_mix: 1.0,
            mix: 1.0,
            frame: 0.0,
        }
    }
}

/// Parsed Adobe `.cube` LUT. The format is a published data specification, so
/// Slate parses it directly rather than depending on a third-party library.
#[derive(Clone, Debug)]
pub struct CubeLut {
    size: usize,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
    one_d: Option<Vec<[f32; 3]>>,
    three_d: Option<Vec<[f32; 3]>>,
}

fn mix32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

fn hash3(x: u32, y: u32, z: u32, seed: u32) -> f32 {
    mix32(
        x.wrapping_mul(0x9e37_79b1)
            ^ y.wrapping_mul(0x85eb_ca6b)
            ^ z.wrapping_mul(0xc2b2_ae35)
            ^ seed,
    ) as f32
        / u32::MAX as f32
}

/// Finite clamp used by the grain controls so malformed animated values can
/// never produce NaN image data.
fn finite_clamp(value: f32, lo: f32, hi: f32) -> f32 {
    if value.is_finite() {
        value.clamp(lo, hi)
    } else {
        lo
    }
}

/// Deterministic, zero-mean, unit-RMS grain field.
///
/// Radius zero leaves the white noise unchanged; larger radii correlate
/// neighbouring samples with a separable box blur. Normalising the field after
/// the blur means `grain_amount` is an RMS granularity control rather than a
/// peak-to-peak amplitude that changes with radius.
fn grain_field(w: usize, h: usize, radius: usize, seed: u32, frame: i32) -> Vec<f32> {
    let len = w * h;
    if len == 0 {
        return Vec::new();
    }
    let mut field = vec![0.0f32; len];
    for y in 0..h {
        for x in 0..w {
            field[y * w + x] = hash3(x as u32, y as u32, frame as u32, seed) - 0.5;
        }
    }
    let field = if radius == 0 {
        field
    } else {
        depth_map::box_blur(&field, w, h, radius)
    };
    let mean = field.iter().sum::<f32>() / len as f32;
    let variance = field
        .iter()
        .map(|v| {
            let d = (*v - mean) as f64;
            d * d
        })
        .sum::<f64>()
        / len as f64;
    let rms = variance.sqrt();
    if rms < 1e-6 {
        return vec![0.0; len];
    }
    field
        .iter()
        .map(|v| ((*v - mean) as f64 / rms) as f32)
        .collect()
}

impl CubeLut {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut size = 0usize;
        let mut is_3d = false;
        let mut domain_min = [0.0f32; 3];
        let mut domain_max = [1.0f32; 3];
        let mut rows: Vec<[f32; 3]> = Vec::new();
        for raw in text.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let mut it = line.split_whitespace();
            let key = it.next().unwrap_or("");
            match key {
                "LUT_3D_SIZE" => {
                    size = it
                        .next()
                        .and_then(|v| v.parse::<usize>().ok())
                        .ok_or_else(|| "invalid LUT_3D_SIZE".to_string())?;
                    is_3d = true;
                }
                "LUT_1D_SIZE" => {
                    size = it
                        .next()
                        .and_then(|v| v.parse::<usize>().ok())
                        .ok_or_else(|| "invalid LUT_1D_SIZE".to_string())?;
                    is_3d = false;
                }
                "DOMAIN_MIN" => {
                    let vals = read3(it.collect::<Vec<_>>().as_slice())?;
                    domain_min = vals;
                }
                "DOMAIN_MAX" => {
                    domain_max = read3(it.collect::<Vec<_>>().as_slice())?;
                }
                "LUT_1D_INPUT_RANGE" => {
                    let vals = read3(it.collect::<Vec<_>>().as_slice())?;
                    domain_min = [vals[0], vals[0], vals[0]];
                    domain_max = [vals[1], vals[1], vals[1]];
                }
                _ => {
                    if let Ok(v) = read3(line.split_whitespace().collect::<Vec<_>>().as_slice()) {
                        rows.push(v);
                    }
                }
            }
        }
        if !(2..=256).contains(&size) {
            return Err("missing or unsupported LUT size (2..256)".into());
        }
        if domain_min
            .iter()
            .zip(domain_max.iter())
            .any(|(a, b)| !b.is_finite() || !a.is_finite() || *b <= *a)
        {
            return Err("invalid LUT domain".into());
        }
        let expected = if is_3d {
            size.checked_mul(size)
                .and_then(|v| v.checked_mul(size))
                .unwrap_or(usize::MAX)
        } else {
            size
        };
        if rows.len() < expected {
            return Err(format!("LUT has {} values, expected {}", rows.len(), expected));
        }
        rows.truncate(expected);
        Ok(Self {
            size,
            domain_min,
            domain_max,
            one_d: if is_3d { None } else { Some(rows.clone()) },
            three_d: if is_3d { Some(rows) } else { None },
        })
    }

    fn norm(&self, value: f32, channel: usize) -> f32 {
        let lo = self.domain_min[channel];
        let span = self.domain_max[channel] - lo;
        ((value - lo) / span).clamp(0.0, 1.0) * (self.size - 1) as f32
    }

    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        if let Some(table) = &self.one_d {
            let mut out = [0.0f32; 3];
            for c in 0..3 {
                out[c] = sample_1d(table, self.norm(rgb[c], c), c);
            }
            return out;
        }
        let Some(table) = &self.three_d else {
            return rgb;
        };
        let r = self.norm(rgb[0], 0);
        let g = self.norm(rgb[1], 1);
        let b = self.norm(rgb[2], 2);
        let (r0, r1) = (r.floor() as usize, (r.ceil() as usize).min(self.size - 1));
        let (g0, g1) = (g.floor() as usize, (g.ceil() as usize).min(self.size - 1));
        let (b0, b1) = (b.floor() as usize, (b.ceil() as usize).min(self.size - 1));
        let (fr, fg, fb) = (r - r0 as f32, g - g0 as f32, b - b0 as f32);
        let idx = |ri: usize, gi: usize, bi: usize| ri + self.size * (gi + self.size * bi);
        let mut out = [0.0f32; 3];
        for c in 0..3 {
            let c00 = table[idx(r0, g0, b0)][c] * (1.0 - fr) + table[idx(r1, g0, b0)][c] * fr;
            let c10 = table[idx(r0, g1, b0)][c] * (1.0 - fr) + table[idx(r1, g1, b0)][c] * fr;
            let c01 = table[idx(r0, g0, b1)][c] * (1.0 - fr) + table[idx(r1, g0, b1)][c] * fr;
            let c11 = table[idx(r0, g1, b1)][c] * (1.0 - fr) + table[idx(r1, g1, b1)][c] * fr;
            let c0 = c00 * (1.0 - fg) + c10 * fg;
            let c1 = c01 * (1.0 - fg) + c11 * fg;
            out[c] = c0 * (1.0 - fb) + c1 * fb;
        }
        out
    }
}

fn read3(parts: &[&str]) -> Result<[f32; 3], String> {
    if parts.len() != 3 {
        return Err("expected three floats".into());
    }
    let mut out = [0.0f32; 3];
    for (i, part) in parts.iter().enumerate() {
        out[i] = part
            .parse::<f32>()
            .map_err(|_| format!("invalid float '{}'", part))?;
    }
    Ok(out)
}

fn sample_1d(table: &[[f32; 3]], pos: f32, channel: usize) -> f32 {
    let i0 = pos.floor() as usize;
    let i1 = (pos.ceil() as usize).min(table.len() - 1);
    let t = pos - i0 as f32;
    table[i0][channel] * (1.0 - t) + table[i1][channel] * t
}

/// Load a `.cube` file. An empty path disables the LUT; parse failures are
/// logged once per render rather than aborting the frame.
pub fn load_lut(path: &str) -> Option<CubeLut> {
    if path.trim().is_empty() {
        return None;
    }
    match fs::read_to_string(path) {
        Ok(text) => match CubeLut::parse(&text) {
            Ok(lut) => Some(lut),
            Err(e) => {
                eprintln!("FilmLook LUT {}: {}", path, e);
                None
            }
        },
        Err(e) => {
            eprintln!("FilmLook LUT {}: {}", path, e);
            None
        }
    }
}

pub fn apply(img: &Image, p: &FilmLookParams) -> Image {
    if img.px.is_empty() {
        return img.clone();
    }
    let (w, h) = (img.w, img.h);
    let lut = if p.lut_enable {
        load_lut(&p.lut_file)
    } else {
        None
    };

    // Gate weave shifts the whole frame by a slowly varying sub-pixel offset.
    let mut woven = img.clone();
    if p.gate_amount.abs() > 0.001 {
        let t = p.frame * p.gate_speed / 24.0;
        let s = p.gate_seed as f32 * 1.7;
        let dx = p.gate_amount
            * ((t * 0.71 + s).sin() * 0.7 + (t * 1.93 + s * 0.31).sin() * 0.3);
        let dy = p.gate_amount
            * ((t * 0.53 + s * 1.3).cos() * 0.7 + (t * 1.37 + s * 0.77).cos() * 0.3);
        woven.px = vec![[0.0; 4]; w * h];
        for y in 0..h {
            for x in 0..w {
                woven.px[y * w + x] = img.sample(x as f32 + dx, y as f32 + dy, true);
            }
        }
    }

    // Halation is a blurred highlight pass tinted warm by default.
    let halo = if p.halation_amount.abs() > 0.001 {
        let mut bright = Image::new(w, h);
        bright.px = woven.px
            .par_iter()
            .map(|px| {
                let l = ops::luma(*px);
                let k = ((l - p.halation_threshold) / (1.0 - p.halation_threshold).max(0.001))
                    .clamp(0.0, 1.0);
                [px[0] * k, px[1] * k, px[2] * k, px[3]]
            })
            .collect();
        Some(ops::blur(&bright, p.halation_size, 2))
    } else {
        None
    };

    let frame_i = p.frame.round() as i32;
    let frame_u = frame_i as u32;
    let grain_seed = p.grain_seed as u32;
    let dust_seed = p.dust_seed as u32;
    let grain_amount = finite_clamp(p.grain_amount, 0.0, 1.0);
    let grain_radius = if p.grain_size.is_finite() {
        p.grain_size.clamp(0.0, 8.0).round() as usize
    } else {
        0
    };
    let grain_tone_response = finite_clamp(p.grain_tone_response, 0.0, 1.0);
    let grain = if grain_amount > 0.0 {
        Some(grain_field(w, h, grain_radius, grain_seed, frame_i))
    } else {
        None
    };
    let dust_size = p.dust_size.max(1.0);
    let mut out = Image::new(w, h);
    out.channels = img.channels.clone();
    out.px = woven
        .px
        .par_iter()
        .enumerate()
        .map(|(i, px)| {
            let x = i % w;
            let y = i / w;
            let mut c = [px[0], px[1], px[2], px[3]];

            if let Some(halo_img) = &halo {
                let g = halo_img.px[i];
                for k in 0..3 {
                    c[k] += g[k] * p.halation_amount * p.halation_color[k];
                }
            }

            // Bleach bypass: pull colour towards a high-contrast monochrome
            // core while keeping the original alpha.
            if p.bleach.abs() > 0.001 {
                let l = ops::luma(c).clamp(0.0, 1.0);
                let mono = (l * l * (3.0 - 2.0 * l)).clamp(0.0, 1.0);
                for k in 0..3 {
                    c[k] = c[k] * (1.0 - p.bleach) + mono * p.bleach;
                }
            }

            if p.tint_strength.abs() > 0.001 {
                for k in 0..3 {
                    c[k] *= 1.0 + (p.tint[k] - 1.0) * p.tint_strength;
                }
            }

            if p.vignette_amount.abs() > 0.001 {
                let nx = (x as f32 / w as f32 - 0.5) * p.vignette_aspect.max(0.1);
                let ny = y as f32 / h as f32 - 0.5;
                let r = (nx * nx + ny * ny).sqrt() / 0.7071;
                let fall = ops::smoothstep(
                    p.vignette_size,
                    (p.vignette_size + p.vignette_softness).max(p.vignette_size + 0.001),
                    r,
                );
                let k = 1.0 - p.vignette_amount * fall;
                for channel in &mut c[0..3] {
                    *channel *= k;
                }
            }

            if p.dust_amount.abs() > 0.001 {
                let cell = hash3(
                    (x as f32 / dust_size) as u32,
                    (y as f32 / dust_size) as u32,
                    frame_u,
                    dust_seed,
                );
                if cell > 0.996 {
                    let k = 1.0 - p.dust_amount * ((cell - 0.996) / 0.004);
                    for channel in &mut c[0..3] {
                        *channel *= k;
                    }
                }
                let scratch = hash3(x as u32, frame_u, 17, dust_seed ^ 0x9e37_79b1);
                if scratch > 0.998 {
                    let k = 1.0 - p.dust_amount * ((scratch - 0.998) / 0.002) * 0.5;
                    for channel in &mut c[0..3] {
                        *channel *= k;
                    }
                }
            }

            if let Some(field) = grain.as_ref() {
                // Correlated grain is most visible in shadows and midtones;
                // highlights progressively lose grain as tone response rises.
                let luma = ops::luma(c).clamp(0.0, 1.0);
                let tone = 1.0
                    - grain_tone_response * ops::smoothstep(0.65, 1.0, luma);
                let tone = finite_clamp(tone, 0.0, 1.0);
                for k in 0..3 {
                    let color = if p.grain_color[k].is_finite() {
                        p.grain_color[k]
                    } else {
                        0.0
                    };
                    c[k] += field[i] * grain_amount * tone * color;
                }
            }

            if let Some(lut) = &lut {
                let mapped = lut.apply([c[0], c[1], c[2]]);
                for k in 0..3 {
                    c[k] = ops::lerp4(
                        [c[0], c[1], c[2], c[3]],
                        [mapped[0], mapped[1], mapped[2], c[3]],
                        p.lut_mix,
                    )[k];
                }
            }

            for k in 0..3 {
                c[k] = c[k].clamp(0.0, 4.0);
            }
            ops::lerp4(img.px[i], c, p.mix)
        })
        .collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_identity_3d_is_unchanged() {
        let mut text = String::from("TITLE \"identity\"\nLUT_3D_SIZE 2\n");
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    text.push_str(&format!(
                        "{} {} {}\n",
                        r as f32, g as f32, b as f32
                    ));
                }
            }
        }
        let lut = CubeLut::parse(&text).expect("parse identity");
        let mapped = lut.apply([0.3, 0.6, 0.9]);
        assert!((mapped[0] - 0.3).abs() < 1e-5, "{:?}", mapped);
        assert!((mapped[1] - 0.6).abs() < 1e-5, "{:?}", mapped);
        assert!((mapped[2] - 0.9).abs() < 1e-5, "{:?}", mapped);
    }

    #[test]
    fn cube_1d_swaps_red_and_blue() {
        let text = "LUT_1D_SIZE 2\n1 0 1\n0 0 0\n";
        let lut = CubeLut::parse(text).expect("parse 1d");
        let mapped = lut.apply([0.25, 0.5, 0.75]);
        assert!((mapped[0] - 0.75).abs() < 1e-5, "{:?}", mapped);
        assert!((mapped[2] - 0.25).abs() < 1e-5, "{:?}", mapped);
    }

    #[test]
    fn supplied_warm_cube_lut_loads() {
        let lut = load_lut(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/filmlook-warm.cube"
        ))
        .expect("supplied warm LUT should parse");
        let mapped = lut.apply([0.5, 0.5, 0.5]);
        assert!(mapped[0] > mapped[2], "{:?}", mapped);
    }

    #[test]
    fn film_look_changes_bright_pixels_and_preserves_alpha() {
        let mut img = Image::new(32, 32);
        for y in 0..32 {
            for x in 0..32 {
                img.px[y * 32 + x] = [0.8, 0.7, 0.5, 1.0];
            }
        }
        let params = FilmLookParams {
            halation_amount: 0.5,
            bleach: 0.2,
            vignette_amount: 0.4,
            grain_amount: 0.1,
            ..Default::default()
        };
        let out = apply(&img, &params);
        assert_eq!(out.px[0][3], 1.0);
        assert!((out.px[0][0] - img.px[0][0]).abs() > 0.001);
    }

    #[test]
    fn film_look_mix_zero_preserves_input() {
        let mut img = Image::new(8, 8);
        for (i, p) in img.px.iter_mut().enumerate() {
            *p = [i as f32 / 64.0, 0.5, 0.25, 1.0];
        }
        let params = FilmLookParams {
            grain_amount: 0.5,
            halation_amount: 0.5,
            mix: 0.0,
            ..Default::default()
        };
        let out = apply(&img, &params);
        assert_eq!(out.px, img.px);
    }

    fn flat_image(w: usize, h: usize, value: f32) -> Image {
        let mut img = Image::new(w, h);
        for px in &mut img.px {
            *px = [value, value, value, 1.0];
        }
        img
    }

    fn grain_params(amount: f32, radius: f32, tone_response: f32) -> FilmLookParams {
        FilmLookParams {
            grain_amount: amount,
            grain_size: radius,
            grain_tone_response: tone_response,
            grain_seed: 7,
            halation_amount: 0.0,
            bleach: 0.0,
            gate_amount: 0.0,
            vignette_amount: 0.0,
            dust_amount: 0.0,
            tint_strength: 0.0,
            mix: 1.0,
            ..Default::default()
        }
    }

    fn rgb_stddev(img: &Image) -> f32 {
        let mut sum = 0.0f64;
        let mut sum_sq = 0.0f64;
        let mut count = 0usize;
        for px in &img.px {
            for k in 0..3 {
                let v = px[k] as f64;
                sum += v;
                sum_sq += v * v;
                count += 1;
            }
        }
        let mean = sum / count as f64;
        (sum_sq / count as f64 - mean * mean).max(0.0).sqrt() as f32
    }

    fn horizontal_difference(img: &Image) -> f32 {
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for y in 0..img.h {
            for x in 0..img.w.saturating_sub(1) {
                let a = img.px[y * img.w + x];
                let b = img.px[y * img.w + x + 1];
                for k in 0..3 {
                    sum += (a[k] - b[k]).abs() as f64;
                    count += 1;
                }
            }
        }
        (sum / count.max(1) as f64) as f32
    }

    #[test]
    fn grain_amount_controls_measured_rms() {
        let img = flat_image(64, 64, 0.5);
        let weak = apply(&img, &grain_params(0.02, 0.0, 0.0));
        let strong = apply(&img, &grain_params(0.12, 0.0, 0.0));
        assert!(rgb_stddev(&strong) > rgb_stddev(&weak) * 3.0);
    }

    #[test]
    fn grain_radius_correlates_neighbouring_pixels() {
        let img = flat_image(64, 64, 0.5);
        let white = apply(&img, &grain_params(0.2, 0.0, 0.0));
        let correlated = apply(&img, &grain_params(0.2, 2.0, 0.0));
        assert!(
            horizontal_difference(&correlated) < horizontal_difference(&white) * 0.7,
            "white {}, correlated {}",
            horizontal_difference(&white),
            horizontal_difference(&correlated)
        );
    }

    #[test]
    fn grain_is_deterministic_and_seed_dependent() {
        let img = flat_image(32, 32, 0.5);
        let a = apply(&img, &grain_params(0.2, 2.0, 0.0));
        let b = apply(&img, &grain_params(0.2, 2.0, 0.0));
        let mut other = grain_params(0.2, 2.0, 0.0);
        other.grain_seed = 8;
        let c = apply(&img, &other);
        assert_eq!(a.px, b.px);
        assert_ne!(a.px, c.px);
    }

    #[test]
    fn tone_response_reduces_highlight_grain() {
        let mid = apply(&flat_image(48, 48, 0.5), &grain_params(0.2, 0.0, 1.0));
        let high = apply(&flat_image(48, 48, 0.95), &grain_params(0.2, 0.0, 1.0));
        assert!(rgb_stddev(&high) < rgb_stddev(&mid) * 0.3);
    }

    #[test]
    fn film_look_preserves_sidecar_channels() {
        let mut img = flat_image(8, 8, 0.5);
        img.channels.insert("Z".to_string(), vec![0.25; 64]);
        let out = apply(&img, &grain_params(0.1, 1.0, 0.35));
        assert_eq!(out.channels.get("Z"), Some(&vec![0.25; 64]));
    }
}
