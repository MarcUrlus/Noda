use super::Image;
use rayon::prelude::*;

/// `screenType` value for the Pick mode, where the Screen Colour parameter
/// supplies the clean reference and the C clip is not consulted.
pub const SPECK_SCREEN_PICK: usize = 2;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SpeckScreen {
    Green,
    Blue,
}

impl SpeckScreen {
    pub fn from_pick(color: [f32; 4]) -> Self {
        if color[1] >= color[2] {
            SpeckScreen::Green
        } else {
            SpeckScreen::Blue
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SpeckReplace {
    None,
    Source,
    HardColor,
    SoftColor,
}

impl SpeckReplace {
    pub fn from_index(i: usize) -> Self {
        match i {
            1 => SpeckReplace::Source,
            2 => SpeckReplace::HardColor,
            3 => SpeckReplace::SoftColor,
            _ => SpeckReplace::None,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SpeckSourceAlpha {
    Ignore,
    AddToInside,
}

impl SpeckSourceAlpha {
    pub fn from_index(i: usize) -> Self {
        match i {
            1 => SpeckSourceAlpha::AddToInside,
            _ => SpeckSourceAlpha::Ignore,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SpeckOutput {
    Source,
    SourceAlpha,
    CleanPlate,
    ScreenMatte,
    InsideMask,
    OutsideMask,
    CombinedMatte,
    Status,
    Intermediate,
    Premultiplied,
    Unpremultiplied,
    Composite,
}

impl SpeckOutput {
    pub fn from_index(i: usize) -> Self {
        match i {
            1 => SpeckOutput::SourceAlpha,
            2 => SpeckOutput::CleanPlate,
            3 => SpeckOutput::ScreenMatte,
            4 => SpeckOutput::InsideMask,
            5 => SpeckOutput::OutsideMask,
            6 => SpeckOutput::CombinedMatte,
            7 => SpeckOutput::Status,
            8 => SpeckOutput::Intermediate,
            9 => SpeckOutput::Premultiplied,
            10 => SpeckOutput::Unpremultiplied,
            11 => SpeckOutput::Composite,
            _ => SpeckOutput::Source,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SpeckParams {
    pub screen: SpeckScreen,
    pub screen_color: [f32; 4],
    pub no_key: bool,
    pub red_weight: f32,
    pub complement_weight: f32,
    pub alpha_bias: [f32; 4],
    pub despill_bias: [f32; 4],
    pub use_alpha_bias_for_despill: bool,
    pub screen_subtraction: bool,
    pub clamp_alpha: bool,
    pub clip_black: f32,
    pub clip_white: f32,
    pub screen_replace: SpeckReplace,
    pub screen_replace_color: [f32; 4],
    pub source_alpha: SpeckSourceAlpha,
    pub inside_replace: SpeckReplace,
    pub inside_replace_color: [f32; 4],
    pub use_bg_luma: bool,
    pub use_bg_chroma: bool,
    pub colorspace: usize,
    pub output: SpeckOutput,
}

#[derive(Clone, Copy, Debug)]
pub struct SpeckColorParams {
    pub screen: SpeckScreen,
    pub size: f32,
    pub darks: [f32; 4],
    pub lights: [f32; 4],
    pub erode: f32,
    pub patch_black: f32,
    pub filter: bool,
    pub level: f32,
}

// ---------------------------------------------------------------------------
// small private helpers
// ---------------------------------------------------------------------------

fn finite(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

fn clamp01(v: f32) -> f32 {
    let v = finite(v);
    if v < 0.0 {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

/// PIK treats Alpha Bias as a grey reference: PFg and the screen reference
/// are divided by it channel by channel. The bias is normalised to unit
/// Rec. 709 luminance first so its overall brightness cancels in the key.
fn bias_luminance(c: [f32; 4]) -> f32 {
    let b = [
        finite(c[0]).max(0.0001),
        finite(c[1]).max(0.0001),
        finite(c[2]).max(0.0001),
    ];
    let lum = 0.2126 * b[0] + 0.7152 * b[1] + 0.0722 * b[2];
    if lum.is_finite() && lum > 0.0 {
        lum
    } else {
        1.0
    }
}

fn normalised_bias(c: [f32; 4]) -> [f32; 3] {
    let lum = bias_luminance(c);
    let mut b = [
        finite(c[0]).max(0.0001),
        finite(c[1]).max(0.0001),
        finite(c[2]).max(0.0001),
    ];
    for v in b.iter_mut() {
        *v = (*v / lum).min(1.0e30);
    }
    b
}

/// PIK divides the despill bias by the luminance of the alpha bias, not by
/// the per-channel alpha bias colour used for the key. The result is a gain
/// applied to the screen colour when subtracting spill; it is never added to
/// the foreground as a constant colour offset.
fn normalised_despill_bias(raw: [f32; 4], alpha_bias: [f32; 4]) -> [f32; 3] {
    let lum = bias_luminance(alpha_bias);
    let mut b = [
        finite(raw[0]).max(0.0001),
        finite(raw[1]).max(0.0001),
        finite(raw[2]).max(0.0001),
    ];
    for v in b.iter_mut() {
        *v = (*v / lum).min(1.0e30);
    }
    b
}

fn finite4(c: [f32; 4]) -> [f32; 4] {
    [
        finite(c[0]),
        finite(c[1]),
        finite(c[2]),
        finite(c[3]),
    ]
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let t = clamp01(t);
    finite4([
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ])
}

/// PIK applies a replace colour only where the matte was raised by the screen
/// range or by the inside mask. `amount` is that raise, not the whole matte:
/// an opaque foreground with a zero raise must keep its own colour.
fn apply_replace(
    keyed: [f32; 4],
    src: [f32; 4],
    mode: SpeckReplace,
    color: [f32; 4],
    amount: f32,
) -> [f32; 4] {
    let t = clamp01(amount);
    if t <= 0.0 {
        return keyed;
    }
    match mode {
        SpeckReplace::None => keyed,
        SpeckReplace::Source => lerp4(keyed, src, t),
        SpeckReplace::HardColor => lerp4(keyed, color, t),
        SpeckReplace::SoftColor => lerp4(keyed, color, t * 0.5),
    }
}

fn get_px(img: &Image, x: usize, y: usize) -> [f32; 4] {
    let xx = if x < img.w { x } else { img.w - 1 };
    let yy = if y < img.h { y } else { img.h - 1 };
    img.px[yy * img.w + xx]
}

fn straight(c: [f32; 4]) -> [f32; 4] {
    if c[3] <= 1e-4 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let inv = 1.0 / c[3];
    [c[0] * inv, c[1] * inv, c[2] * inv, c[3]]
}

fn mask_value(c: [f32; 4]) -> f32 {
    let lum = (c[0] + c[1] + c[2]) / 3.0;
    if lum.abs() > 1e-6 {
        clamp01(lum)
    } else {
        clamp01(c[3])
    }
}

fn grey4(v: f32) -> [f32; 4] {
    let v = clamp01(v);
    [v, v, v, 1.0]
}

fn bounded_radius(r: f32) -> usize {
    if !r.is_finite() {
        return 0;
    }
    r.max(0.0).min(64.0).round() as usize
}

fn box_blur(img: &Image, radius: f32) -> Image {
    let r = bounded_radius(radius);
    let mut out = Image::new(img.w, img.h);
    let n = ((2 * r + 1) * (2 * r + 1)) as f32;
    let hx = img.h as isize - 1;
    let wx = img.w as isize - 1;
    out.px
        .par_chunks_mut(img.w)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, dst) in row.iter_mut().enumerate() {
                let mut sum = [0.0f32; 4];
                for dy in -(r as isize)..=(r as isize) {
                    let sy = (y as isize + dy).clamp(0, hx) as usize;
                    for dx in -(r as isize)..=(r as isize) {
                        let sx = (x as isize + dx).clamp(0, wx) as usize;
                        let c = img.px[sy * img.w + sx];
                        for k in 0..4 {
                            sum[k] += c[k];
                        }
                    }
                }
                for k in 0..4 {
                    dst[k] = finite(sum[k] / n);
                }
            }
        });
    out
}

fn erode_mask(mask: &[f32], w: usize, h: usize, radius: f32) -> Vec<f32> {
    let r = bounded_radius(radius);
    let mut out = vec![1.0f32; w * h];
    let hx = h as isize - 1;
    let wx = w as isize - 1;
    out.par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, dst) in row.iter_mut().enumerate() {
                let mut m = 1.0f32;
                for dy in -(r as isize)..=(r as isize) {
                    let sy = (y as isize + dy).clamp(0, hx) as usize;
                    for dx in -(r as isize)..=(r as isize) {
                        let sx = (x as isize + dx).clamp(0, wx) as usize;
                        m = m.min(mask[sy * w + sx]);
                    }
                }
                *dst = m;
            }
        });
    out
}

// ---------------------------------------------------------------------------
// Speck
// ---------------------------------------------------------------------------

pub fn speck_key(
    fg: &Image,
    pfg: Option<&Image>,
    clean: Option<&Image>,
    bg: Option<&Image>,
    inside: Option<&Image>,
    outside: Option<&Image>,
    p: &SpeckParams,
) -> Image {
    let mut out = Image::new(fg.w, fg.h);
    let cb = clamp01(p.clip_black);
    let cw = clamp01(p.clip_white);
    let rw = finite(p.red_weight);
    let cwght = finite(p.complement_weight);
    let alpha_bias = normalised_bias(p.alpha_bias);
    let despill_bias = normalised_despill_bias(
        if p.use_alpha_bias_for_despill {
            p.alpha_bias
        } else {
            p.despill_bias
        },
        p.alpha_bias,
    );
    let (sc, o1, o2) = match p.screen {
        SpeckScreen::Green => (1usize, 0usize, 2usize),
        SpeckScreen::Blue => (2usize, 0usize, 1usize),
    };

    out.px
        .par_chunks_mut(fg.w)
        .enumerate()
        .for_each(|(y, row)| {
        for (x, dst) in row.iter_mut().enumerate() {
            let src = get_px(fg, x, y);
            let a = clamp01(src[3]);
            let mut srgb = straight(src);

            if let Some(im) = pfg {
                srgb = straight(get_px(im, x, y));
            }

            if p.colorspace == 1 {
                for k in 0..3 {
                    srgb[k] = srgb[k].max(0.0).powf(2.2);
                }
            }

            // PIK normalises only the colour used for key measurement (PFg
            // and the screen reference), not the Fg colour used for output.
            let mut key_rgb = [0.0f32; 3];
            for k in 0..3 {
                key_rgb[k] = finite(srgb[k] / alpha_bias[k]);
            }

            let mut cl = clean.map(|im| straight(get_px(im, x, y))).unwrap_or([0.0; 4]);
            for k in 0..3 {
                cl[k] = finite(cl[k] / alpha_bias[k]);
            }
            let src_sig = key_rgb[sc] - rw * key_rgb[o1] - cwght * key_rgb[o2];
            let cln_sig = cl[sc] - rw * cl[o1] - cwght * cl[o2];
            // PIK's key is 1 - source_key / screen_key: it is a foreground
            // matte, so a pure screen is 0 and a non-screen source is 1.
            let key_alpha = if p.no_key {
                a
            } else if src_sig <= 0.0 || cln_sig <= 0.0 {
                1.0
            } else {
                clamp01(1.0 - src_sig / cln_sig)
            };

            // Clip Black / Clip White reshape the matte. Screen Replace affects
            // only the amount by which this raised the alpha, never the whole
            // opaque foreground.
            let clipped_alpha = if cw > cb {
                clamp01((key_alpha - cb) / (cw - cb))
            } else if key_alpha >= cw {
                1.0
            } else {
                0.0
            };
            let screen_matte = clamp01(clipped_alpha);
            let screen_raise = (screen_matte - key_alpha).max(0.0);

            // An unconnected inside mask is absent (0), not fully opaque; an
            // unconnected outside mask does not remove anything (1). The
            // inside mask fills holes in the key, the outside mask wins last.
            let mut im = inside.map(|m| mask_value(get_px(m, x, y))).unwrap_or(0.0);
            let om = outside.map(|m| mask_value(get_px(m, x, y))).unwrap_or(1.0);
            if matches!(p.source_alpha, SpeckSourceAlpha::AddToInside) {
                im = clamp01(im + a);
            }
            let inside_mask = clamp01(im);
            let outside_mask = clamp01(om);
            let raised = screen_matte + inside_mask * (1.0 - screen_matte);
            let combined = clamp01(raised * outside_mask);
            let inside_raise = (combined - screen_matte).max(0.0);

            let mut keyed = srgb;
            if !p.no_key && p.screen_subtraction {
                // PIK screen subtraction: subtract (1 - alphaKey) times the
                // screen colour, divided by the despill bias. Opaque
                // foreground pixels keep their original colour; only pixels
                // containing screen spill lose screen-coloured energy.
                let spill = clamp01(key_alpha) - 1.0;
                for k in 0..3 {
                    keyed[k] = finite(srgb[k] + cl[k] * despill_bias[k] * spill).max(0.0);
                }
            }

            // Where the clip lowered the matte, premultiply the colour by the
            // same ratio, as PIK does, before adding any replacement colour.
            if key_alpha > screen_matte && key_alpha > 0.0 {
                let ratio = screen_matte / key_alpha;
                for k in 0..3 {
                    keyed[k] *= ratio;
                }
            }

            if p.colorspace == 1 {
                for k in 0..3 {
                    keyed[k] = keyed[k].max(0.0).powf(1.0 / 2.2);
                }
            }
            for k in 0..3 {
                keyed[k] = clamp01(keyed[k]);
            }

            keyed = apply_replace(
                keyed,
                src,
                p.screen_replace,
                p.screen_replace_color,
                screen_raise,
            );
            keyed = apply_replace(
                keyed,
                src,
                p.inside_replace,
                p.inside_replace_color,
                inside_raise,
            );
            let px = match p.output {
                SpeckOutput::Source => src,
                SpeckOutput::SourceAlpha => [a, a, a, 1.0],
                SpeckOutput::CleanPlate => clean
                    .map(|im| get_px(im, x, y))
                    .unwrap_or([0.0, 0.0, 0.0, 1.0]),
                SpeckOutput::ScreenMatte => grey4(screen_matte),
                SpeckOutput::InsideMask => grey4(inside_mask),
                SpeckOutput::OutsideMask => grey4(outside_mask),
                SpeckOutput::CombinedMatte => grey4(combined),
                SpeckOutput::Status => [screen_matte, inside_mask, outside_mask, 1.0],
                SpeckOutput::Intermediate => [keyed[0], keyed[1], keyed[2], combined],
                SpeckOutput::Premultiplied => [
                    keyed[0] * combined,
                    keyed[1] * combined,
                    keyed[2] * combined,
                    combined,
                ],
                SpeckOutput::Unpremultiplied => [keyed[0], keyed[1], keyed[2], combined],
                SpeckOutput::Composite => {
                    let b = bg.map(|im| get_px(im, x, y)).unwrap_or([0.0, 0.0, 0.0, 1.0]);
                    let m = combined;
                    [
                        keyed[0] * m + b[0] * (1.0 - m),
                        keyed[1] * m + b[1] * (1.0 - m),
                        keyed[2] * m + b[2] * (1.0 - m),
                        1.0,
                    ]
                }
            };
            *dst = finite4(px);
        }
        });
    out
}

// ---------------------------------------------------------------------------
// SpeckColor
// ---------------------------------------------------------------------------

pub fn speck_color(src: &Image, inside: Option<&Image>, p: &SpeckColorParams) -> Image {
    let w = src.w;
    let h = src.h;

    let mut holdout = vec![1.0f32; w * h];
    if let Some(im) = inside {
        holdout
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, dst) in row.iter_mut().enumerate() {
                    *dst = mask_value(get_px(im, x, y));
                }
            });
    }
    let holdout = erode_mask(&holdout, w, h, p.erode);

    let (sc, o1, o2) = match p.screen {
        SpeckScreen::Green => (1usize, 0usize, 2usize),
        SpeckScreen::Blue => (2usize, 0usize, 1usize),
    };

    let mut plate = Image::new(w, h);
    plate.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, dst) in row.iter_mut().enumerate() {
            let idx = y * w + x;
            let s = straight(get_px(src, x, y));
            let sig = finite(s[sc] - s[o1] - s[o2]);
            let screen_amt = clamp01(sig);
            let fg = clamp01((1.0 - screen_amt) * holdout[idx]);
            for k in 0..3 {
                dst[k] = finite(s[k] * (1.0 - fg));
            }
            dst[3] = 1.0;
        }
    });

    let radius = finite(p.size).max(0.0).min(64.0);
    let blurred = box_blur(&plate, radius);

    let mut graded = Image::new(w, h);
    let black = clamp01(p.patch_black);
    let lv = finite(p.level);
    graded.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, dst) in row.iter_mut().enumerate() {
            let idx = y * w + x;
            for k in 0..4 {
                let lo = finite(p.darks[k]);
                let hi = finite(p.lights[k]);
                let v = blurred.px[idx][k];
                let g = if hi > lo + 1e-9 {
                    finite((v - lo) / (hi - lo))
                } else {
                    v
                };
                let mut g = clamp01(g);
                g = g.max(black);
                g = clamp01(g + lv);
                dst[k] = g;
            }
        }
    });

    if p.filter {
        graded = box_blur(&graded, radius * 0.5);
    }

    let mut out = Image::new(w, h);
    out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, dst) in row.iter_mut().enumerate() {
            let idx = y * w + x;
            let c = graded.px[idx];
            let other = c[o1].max(c[o2]);
            let s = clamp01(c[sc].max(other));
            for k in 0..3 {
                dst[k] = finite(c[k].min(s));
            }
            dst[sc] = s;
            dst[3] = 1.0;
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_params() -> SpeckParams {
        SpeckParams {
            screen: SpeckScreen::Green,
            screen_color: [0.0, 1.0, 0.0, 1.0],
            no_key: false,
            red_weight: 1.0,
            complement_weight: 1.0,
            alpha_bias: [0.0; 4],
            despill_bias: [0.0; 4],
            use_alpha_bias_for_despill: false,
            screen_subtraction: false,
            clamp_alpha: true,
            clip_black: 0.0,
            clip_white: 1.0,
            screen_replace: SpeckReplace::None,
            screen_replace_color: [0.0; 4],
            source_alpha: SpeckSourceAlpha::Ignore,
            inside_replace: SpeckReplace::None,
            inside_replace_color: [0.0; 4],
            use_bg_luma: false,
            use_bg_chroma: false,
            colorspace: 0,
            output: SpeckOutput::ScreenMatte,
        }
    }

    // Spec section 9, item 8.
    #[test]
    fn speck_pure_green_frame_near_zero_screen_matte() {
        let w = 4;
        let h = 4;
        let mut fg = Image::new(w, h);
        let mut clean = Image::new(w, h);
        for c in fg.px.iter_mut() {
            *c = [0.0, 1.0, 0.0, 1.0];
        }
        for c in clean.px.iter_mut() {
            *c = [0.0, 1.0, 0.0, 1.0];
        }
        let p = key_params();
        let out = speck_key(&fg, None, Some(&clean), None, None, None, &p);
        for c in out.px.iter() {
            assert!(c[0].abs() < 1e-3, "screen matte was {}", c[0]);
        }
    }

    #[test]
    fn combined_matte_follows_the_foreground_key_not_its_inverse() {
        let w = 4;
        let h = 4;
        let mut fg = Image::new(w, h);
        let mut clean = Image::new(w, h);
        for c in fg.px.iter_mut() {
            *c = [0.0, 1.0, 0.0, 1.0];
        }
        for c in clean.px.iter_mut() {
            *c = [0.0, 1.0, 0.0, 1.0];
        }
        let mut p = key_params();
        p.output = SpeckOutput::CombinedMatte;
        let screen = speck_key(&fg, None, Some(&clean), None, None, None, &p);
        assert!(screen.px.iter().all(|c| c[0] < 1e-3), "pure screen became opaque");

        for c in fg.px.iter_mut() {
            *c = [1.0, 0.0, 0.0, 1.0];
        }
        let foreground = speck_key(&fg, None, Some(&clean), None, None, None, &p);
        assert!(
            foreground.px.iter().all(|c| c[0] > 0.999),
            "foreground was cut away by an inverted matte"
        );
    }

    #[test]
    fn speck_despill_keeps_an_opaque_foreground_unchanged() {
        let fg = Image::filled(1, 1, [0.20, 0.10, 0.15, 1.0]);
        let clean = Image::filled(1, 1, [0.15, 0.70, 0.20, 1.0]);
        let mut p = key_params();
        p.alpha_bias = [0.5; 4];
        p.despill_bias = [0.5; 4];
        p.screen_subtraction = true;
        p.output = SpeckOutput::Unpremultiplied;
        for use_alpha in [false, true] {
            p.use_alpha_bias_for_despill = use_alpha;
            let out = speck_key(&fg, None, Some(&clean), None, None, None, &p);
            let c = out.px[0];
            for k in 0..3 {
                assert!(
                    (c[k] - fg.px[0][k]).abs() < 1e-3,
                    "opaque foreground channel {k} was tinted to {} (use_alpha={use_alpha})",
                    c[k]
                );
            }
            assert!((c[3] - 1.0).abs() < 1e-3, "alpha was {}", c[3]);
        }
    }

    #[test]
    fn speck_soft_replace_does_not_wash_an_opaque_foreground() {
        let fg = Image::filled(1, 1, [0.20, 0.10, 0.15, 1.0]);
        let clean = Image::filled(1, 1, [0.15, 0.70, 0.20, 1.0]);
        let mut p = key_params();
        p.alpha_bias = [0.5; 4];
        p.use_alpha_bias_for_despill = true;
        p.screen_subtraction = true;
        p.screen_replace = SpeckReplace::SoftColor;
        p.inside_replace = SpeckReplace::SoftColor;
        p.screen_replace_color = [0.5; 4];
        p.inside_replace_color = [0.5; 4];
        p.output = SpeckOutput::Unpremultiplied;
        let out = speck_key(&fg, None, Some(&clean), None, None, None, &p);
        let c = out.px[0];
        for k in 0..3 {
            assert!(
                (c[k] - fg.px[0][k]).abs() < 1e-3,
                "replace colours washed channel {k} to {}",
                c[k]
            );
        }
    }

    #[test]
    fn speck_inside_mask_fills_a_hole_without_tinting_the_rest() {
        let mut fg_px = vec![[0.0, 1.0, 0.0, 1.0]; 2];
        fg_px[1] = [0.20, 0.10, 0.15, 1.0];
        let fg = Image {
            w: 2,
            h: 1,
            px: fg_px,
            alpha_state: super::super::AlphaState::Premultiplied,
            channels: Default::default(),
            windows: None,
            deep: None,
        };
        let clean = Image::filled(2, 1, [0.0, 1.0, 0.0, 1.0]);
        let inside = Image {
            w: 2,
            h: 1,
            px: vec![[1.0, 1.0, 1.0, 1.0], [0.0, 0.0, 0.0, 1.0]],
            alpha_state: super::super::AlphaState::Premultiplied,
            channels: Default::default(),
            windows: None,
            deep: None,
        };
        let mut p = key_params();
        p.alpha_bias = [0.5; 4];
        p.screen_replace = SpeckReplace::SoftColor;
        p.inside_replace = SpeckReplace::SoftColor;
        p.screen_replace_color = [0.5; 4];
        p.inside_replace_color = [0.5; 4];
        p.output = SpeckOutput::CombinedMatte;
        let out = speck_key(&fg, None, Some(&clean), None, Some(&inside), None, &p);
        assert!(out.px[0][0] > 0.99, "inside mask did not fill the hole");
        assert!(out.px[1][0] > 0.99, "opaque foreground lost its matte");
    }

    #[test]
    fn speck_despill_removes_the_screen_from_a_pure_screen_pixel() {
        let screen = Image::filled(1, 1, [0.0, 1.0, 0.0, 1.0]);
        let mut p = key_params();
        p.alpha_bias = [0.5; 4];
        p.despill_bias = [0.5; 4];
        p.use_alpha_bias_for_despill = true;
        p.screen_subtraction = true;
        p.output = SpeckOutput::Unpremultiplied;
        let out = speck_key(&screen, None, Some(&screen), None, None, None, &p);
        let c = out.px[0];
        for k in 0..3 {
            assert!(c[k] < 1e-3, "screen channel {k} survived despill: {}", c[k]);
        }
    }

    // Spec section 9, item 9.
    #[test]
    fn speck_color_constant_frame_finite_and_stable() {
        let w = 8;
        let h = 8;
        let mut src = Image::new(w, h);
        for c in src.px.iter_mut() {
            *c = [0.0, 1.0, 0.0, 1.0];
        }
        let p = SpeckColorParams {
            screen: SpeckScreen::Green,
            size: 2.0,
            darks: [0.0; 4],
            lights: [1.0; 4],
            erode: 1.0,
            patch_black: 0.0,
            filter: true,
            level: 0.0,
        };
        let a = speck_color(&src, None, &p);
        let b = speck_color(&src, None, &p);
        for (ca, cb) in a.px.iter().zip(b.px.iter()) {
            for k in 0..4 {
                assert!(ca[k].is_finite(), "non finite channel {}", k);
                assert!((ca[k] - cb[k]).abs() < 1e-6, "unstable output");
            }
        }
    }

    #[test]
    fn enum_index_mappings() {
        assert_eq!(SpeckScreen::from_pick([0.0, 1.0, 0.0, 1.0]), SpeckScreen::Green);
        assert_eq!(SpeckScreen::from_pick([0.0, 0.0, 1.0, 1.0]), SpeckScreen::Blue);
        assert_eq!(SpeckReplace::from_index(1), SpeckReplace::Source);
        assert_eq!(SpeckReplace::from_index(2), SpeckReplace::HardColor);
        assert_eq!(SpeckReplace::from_index(3), SpeckReplace::SoftColor);
        assert_eq!(SpeckReplace::from_index(4), SpeckReplace::None);
        assert_eq!(SpeckSourceAlpha::from_index(1), SpeckSourceAlpha::AddToInside);
        assert_eq!(SpeckSourceAlpha::from_index(0), SpeckSourceAlpha::Ignore);
        assert_eq!(SpeckOutput::from_index(0), SpeckOutput::Source);
        assert_eq!(SpeckOutput::from_index(3), SpeckOutput::ScreenMatte);
        assert_eq!(SpeckOutput::from_index(11), SpeckOutput::Composite);
        assert_eq!(SpeckOutput::from_index(99), SpeckOutput::Source);
    }
}
