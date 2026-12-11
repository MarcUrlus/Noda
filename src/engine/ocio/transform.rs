//! OCIO transform model: parsing and evaluation.
//!
//! A [`Transform`] is a resolved, self-contained colour operation. Parsing turns
//! the tagged YAML nodes of a `.ocio` file into these, so evaluation never has to
//! look anything up again.

use super::aces2;
use super::colorimetry as cm;
use super::yaml::Node;

/// How negative values are treated by exponent and log transforms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NegativeStyle {
    /// Keep the sign and mirror the curve.
    Mirror,
    /// Clamp negatives to zero.
    Clamp,
    /// Pass negatives through untouched.
    PassThru,
    /// Linear extension of the curve for negatives.
    Linear,
}

impl NegativeStyle {
    fn parse(s: &str) -> NegativeStyle {
        match s {
            "clamp" => NegativeStyle::Clamp,
            "pass_thru" => NegativeStyle::PassThru,
            "linear" => NegativeStyle::Linear,
            _ => NegativeStyle::Mirror,
        }
    }
}

/// Per-channel transfer curve used by display-oriented builtins.
#[derive(Clone, Copy, Debug)]
pub enum Curve {
    /// sRGB / Rec.709 piecewise curve, negatives mirrored.
    SrgbEncode,
    /// Power law with the given exponent, negatives mirrored.
    GammaEncode(f64),
    /// ST-2084 (PQ), where 1.0 in the source is 100 nits.
    Pq,
}

/// A resolved builtin transform style.
#[derive(Clone, Debug)]
pub enum Builtin {
    /// A plain 3x3 matrix.
    Matrix(cm::Mat3),
    /// A 3x3 matrix followed by a per-channel display curve.
    MatrixCurve(cm::Mat3, Curve),
    /// ACES 2.0 output transform, scene reference to CIE XYZ-D65.
    Aces2(aces2::Aces2Output),
}

/// A colour operation applied to linear RGB.
#[derive(Clone, Debug)]
pub enum Transform {
    Matrix { m: cm::Mat3, offset: [f64; 3] },
    Exponent { gamma: [f64; 3], neg: NegativeStyle },
    ExponentWithLinear { gamma: [f64; 3], offset: [f64; 3], neg: NegativeStyle },
    Log { base: f64, neg: NegativeStyle },
    Range { min_in: f64, max_in: f64, min_out: f64, max_out: f64, clamp: bool },
    Cdl { slope: [f64; 3], offset: [f64; 3], power: [f64; 3], sat: f64 },
    Group(Vec<Transform>),
    Builtin(Builtin),
    Inverse(Box<Transform>),
}

impl Transform {
    pub fn identity() -> Transform {
        Transform::Matrix { m: cm::IDENTITY, offset: [0.0; 3] }
    }

    /// Apply the transform in place.
    pub fn apply(&self, rgb: &mut [f32; 3]) {
        match self {
            Transform::Matrix { m, offset } => {
                let v = [rgb[0] as f64, rgb[1] as f64, rgb[2] as f64];
                let o = cm::mat_vec(m, v);
                for i in 0..3 {
                    rgb[i] = (o[i] + offset[i]) as f32;
                }
            }
            Transform::Exponent { gamma, neg } => {
                for i in 0..3 {
                    rgb[i] = exponent_fwd(rgb[i] as f64, gamma[i], *neg) as f32;
                }
            }
            Transform::ExponentWithLinear { gamma, offset, neg } => {
                for i in 0..3 {
                    rgb[i] = exponent_linear_fwd(rgb[i] as f64, gamma[i], offset[i], *neg) as f32;
                }
            }
            Transform::Log { base, neg } => {
                for i in 0..3 {
                    rgb[i] = log_fwd(rgb[i] as f64, *base, *neg) as f32;
                }
            }
            Transform::Range { min_in, max_in, min_out, max_out, clamp } => {
                let scale = if (max_in - min_in).abs() > 1e-12 {
                    (max_out - min_out) / (max_in - min_in)
                } else {
                    0.0
                };
                for i in 0..3 {
                    let mut v = (rgb[i] as f64 - min_in) * scale + min_out;
                    if *clamp {
                        v = v.clamp((*min_out).min(*max_out), (*min_out).max(*max_out));
                    }
                    rgb[i] = v as f32;
                }
            }
            Transform::Cdl { slope, offset, power, sat } => {
                let luma_w = [0.2126, 0.7152, 0.0722];
                let mut v = [0.0f64; 3];
                for i in 0..3 {
                    let x = (rgb[i] as f64 * slope[i] + offset[i]).max(0.0);
                    v[i] = x.powf(power[i]);
                }
                let luma = v[0] * luma_w[0] + v[1] * luma_w[1] + v[2] * luma_w[2];
                for i in 0..3 {
                    rgb[i] = (luma + (v[i] - luma) * sat) as f32;
                }
            }
            Transform::Group(list) => {
                for t in list {
                    t.apply(rgb);
                }
            }
            Transform::Builtin(b) => apply_builtin(b, rgb),
            Transform::Inverse(inner) => inner.apply_inverse(rgb),
        }
    }

    /// Apply the inverse of the transform in place.
    pub fn apply_inverse(&self, rgb: &mut [f32; 3]) {
        match self {
            Transform::Matrix { m, offset } => match cm::mat_inverse(m) {
                Some(inv) => {
                    let v = [
                        rgb[0] as f64 - offset[0],
                        rgb[1] as f64 - offset[1],
                        rgb[2] as f64 - offset[2],
                    ];
                    let o = cm::mat_vec(&inv, v);
                    for i in 0..3 {
                        rgb[i] = o[i] as f32;
                    }
                }
                None => {}
            },
            Transform::Exponent { gamma, neg } => {
                for i in 0..3 {
                    rgb[i] = exponent_inv(rgb[i] as f64, gamma[i], *neg) as f32;
                }
            }
            Transform::ExponentWithLinear { gamma, offset, neg } => {
                for i in 0..3 {
                    rgb[i] = exponent_linear_inv(rgb[i] as f64, gamma[i], offset[i], *neg) as f32;
                }
            }
            Transform::Log { base, neg } => {
                for i in 0..3 {
                    rgb[i] = log_inv(rgb[i] as f64, *base, *neg) as f32;
                }
            }
            Transform::Range { min_in, max_in, min_out, max_out, clamp } => {
                let scale = if (max_out - min_out).abs() > 1e-12 {
                    (max_in - min_in) / (max_out - min_out)
                } else {
                    0.0
                };
                for i in 0..3 {
                    let mut v = (rgb[i] as f64 - min_out) * scale + min_in;
                    if *clamp {
                        v = v.clamp((*min_in).min(*max_in), (*min_in).max(*max_in));
                    }
                    rgb[i] = v as f32;
                }
            }
            Transform::Cdl { slope, offset, power, sat } => {
                let luma_w = [0.2126, 0.7152, 0.0722];
                let mut v = [0.0f64; 3];
                let luma_in = rgb[0] as f64 * luma_w[0]
                    + rgb[1] as f64 * luma_w[1]
                    + rgb[2] as f64 * luma_w[2];
                for i in 0..3 {
                    v[i] = luma_in + (rgb[i] as f64 - luma_in) / if *sat != 0.0 { *sat } else { 1.0 };
                    v[i] = (v[i].max(0.0).powf(1.0 / power[i]) - offset[i]) / slope[i];
                }
                for i in 0..3 {
                    rgb[i] = v[i] as f32;
                }
            }
            Transform::Group(list) => {
                for t in list.iter().rev() {
                    t.apply_inverse(rgb);
                }
            }
            Transform::Builtin(_) => {
                // Builtins are display transforms; their inverse is not needed
                // for viewing and is not defined analytically here.
            }
            Transform::Inverse(inner) => inner.apply(rgb),
        }
    }
}

fn apply_builtin(b: &Builtin, rgb: &mut [f32; 3]) {
    match b {
        Builtin::Matrix(m) => {
            let o = cm::mat_vec(m, [rgb[0] as f64, rgb[1] as f64, rgb[2] as f64]);
            for i in 0..3 {
                rgb[i] = o[i] as f32;
            }
        }
        Builtin::MatrixCurve(m, curve) => {
            let o = cm::mat_vec(m, [rgb[0] as f64, rgb[1] as f64, rgb[2] as f64]);
            for i in 0..3 {
                rgb[i] = match curve {
                    Curve::SrgbEncode => cm::linear_to_srgb(o[i]),
                    Curve::GammaEncode(g) => cm::gamma_encode(o[i], *g),
                    Curve::Pq => cm::linear_to_pq(o[i] * 0.01),
                } as f32;
            }
        }
        Builtin::Aces2(t) => t.apply(rgb),
    }
}

// ---------------------------------------------------------------------------
// Transfer helpers
// ---------------------------------------------------------------------------

fn exponent_fwd(v: f64, gamma: f64, neg: NegativeStyle) -> f64 {
    match neg {
        NegativeStyle::PassThru => {
            if v < 0.0 {
                v
            } else {
                v.powf(gamma)
            }
        }
        NegativeStyle::Clamp => v.max(0.0).powf(gamma),
        NegativeStyle::Mirror => v.abs().powf(gamma).copysign(v),
        NegativeStyle::Linear => {
            if v < 0.0 {
                v * gamma
            } else {
                v.powf(gamma)
            }
        }
    }
}

fn exponent_inv(v: f64, gamma: f64, neg: NegativeStyle) -> f64 {
    let g = if gamma.abs() > 1e-12 { 1.0 / gamma } else { 1.0 };
    match neg {
        NegativeStyle::PassThru => {
            if v < 0.0 {
                v
            } else {
                v.powf(g)
            }
        }
        NegativeStyle::Clamp => v.max(0.0).powf(g),
        NegativeStyle::Mirror => v.abs().powf(g).copysign(v),
        NegativeStyle::Linear => {
            if v < 0.0 {
                v / gamma
            } else {
                v.powf(g)
            }
        }
    }
}

/// The sRGB-style curve OCIO builds from `ExponentWithLinearTransform`.
fn is_srgb_curve(gamma: f64, offset: f64) -> bool {
    (gamma - 2.4).abs() < 1e-9 && (offset - 0.055).abs() < 1e-9
}

fn exponent_linear_fwd(v: f64, gamma: f64, offset: f64, neg: NegativeStyle) -> f64 {
    let sign = if v < 0.0 {
        match neg {
            NegativeStyle::PassThru => return v,
            NegativeStyle::Clamp => return 0.0,
            _ => -1.0,
        }
    } else {
        1.0
    };
    let a = v.abs();
    let out = if is_srgb_curve(gamma, offset) {
        cm::srgb_to_linear(a)
    } else if offset.abs() < 1e-12 {
        a.powf(gamma)
    } else {
        ((a + offset) / (1.0 + offset)).powf(gamma)
    };
    out * sign
}

fn exponent_linear_inv(v: f64, gamma: f64, offset: f64, neg: NegativeStyle) -> f64 {
    let sign = if v < 0.0 {
        match neg {
            NegativeStyle::PassThru => return v,
            NegativeStyle::Clamp => return 0.0,
            _ => -1.0,
        }
    } else {
        1.0
    };
    let a = v.abs();
    let out = if is_srgb_curve(gamma, offset) {
        cm::linear_to_srgb(a)
    } else if offset.abs() < 1e-12 {
        a.powf(1.0 / gamma)
    } else {
        ((a).powf(1.0 / gamma)) * (1.0 + offset) - offset
    };
    out * sign
}

fn log_fwd(v: f64, base: f64, neg: NegativeStyle) -> f64 {
    let lb = base.ln();
    match neg {
        NegativeStyle::PassThru => {
            if v < 0.0 {
                v
            } else if v == 0.0 {
                0.0
            } else {
                v.ln() / lb
            }
        }
        NegativeStyle::Clamp => {
            if v <= 0.0 {
                0.0
            } else {
                v.ln() / lb
            }
        }
        NegativeStyle::Mirror => {
            if v == 0.0 {
                0.0
            } else {
                (v.abs().ln() / lb).copysign(v)
            }
        }
        NegativeStyle::Linear => {
            if v <= 0.0 {
                0.0
            } else {
                v.ln() / lb
            }
        }
    }
}

fn log_inv(v: f64, base: f64, neg: NegativeStyle) -> f64 {
    match neg {
        NegativeStyle::PassThru => {
            if v < 0.0 {
                v
            } else if v == 0.0 {
                0.0
            } else {
                base.powf(v)
            }
        }
        _ => {
            if v == 0.0 {
                0.0
            } else {
                base.powf(v.abs()).copysign(v)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Builtin style resolution
// ---------------------------------------------------------------------------

fn curve_for_style(style: &str) -> Option<Builtin> {
    use cm::*;
    let m = |p: &Primaries| xyz_to_rgb(p);
    let b = match style {
        "UTILITY - ACES-AP0_to_CIE-XYZ-D65_BFD" => {
            Builtin::Matrix(mat_mul(&bradford(WHITE_D60, WHITE_D65), &rgb_to_xyz(&ACES_AP0)))
        }
        "DISPLAY - CIE-XYZ-D65_to_sRGB - MIRROR NEGS" => {
            Builtin::MatrixCurve(m(&REC709), Curve::SrgbEncode)
        }
        "DISPLAY - CIE-XYZ-D65_to_REC.1886-REC.709 - MIRROR NEGS" => {
            Builtin::MatrixCurve(m(&REC709), Curve::GammaEncode(2.4))
        }
        "DISPLAY - CIE-XYZ-D65_to_G2.2-REC.709 - MIRROR NEGS" => {
            Builtin::MatrixCurve(m(&REC709), Curve::GammaEncode(2.2))
        }
        "DISPLAY - CIE-XYZ-D65_to_G2.6-P3-D65 - MIRROR NEGS" => {
            Builtin::MatrixCurve(m(&DISPLAY_P3), Curve::GammaEncode(2.6))
        }
        "DISPLAY - CIE-XYZ-D65_to_DisplayP3" | "DISPLAY - CIE-XYZ-D65_to_DisplayP3-HDR" => {
            Builtin::MatrixCurve(m(&DISPLAY_P3), Curve::SrgbEncode)
        }
        "DISPLAY - CIE-XYZ-D65_to_ST2084-P3-D65" => {
            Builtin::MatrixCurve(m(&DISPLAY_P3), Curve::Pq)
        }
        "DISPLAY - CIE-XYZ-D65_to_REC.2100-PQ" => Builtin::MatrixCurve(m(&REC2020), Curve::Pq),
        "DISPLAY - CIE-XYZ-D65_to_CIE-XYZ-D65" => Builtin::Matrix(IDENTITY),
        "ACEScg_to_ACES2065-1" => Builtin::Matrix(rgb_to_rgb(&ACES_AP1, &ACES_AP0)),
        "ACEScc_to_ACES2065-1" => Builtin::Matrix(rgb_to_rgb(&ACES_AP1, &ACES_AP0)),
        "ACEScct_to_ACES2065-1" => Builtin::Matrix(rgb_to_rgb(&ACES_AP1, &ACES_AP0)),
        "CURVE - LINEAR_to_ST-2084" => Builtin::MatrixCurve(IDENTITY, Curve::Pq),
        _ => return None,
    };
    Some(b)
}

/// Resolve a builtin style name into a concrete operation.
pub fn builtin_from_style(style: &str) -> Result<Transform, String> {
    if let Some(b) = curve_for_style(style) {
        // ACEScc/ACEScct are a curve followed by the AP1 to AP0 matrix, and the
        // curve must run first, so they are built as an explicit group.
        return Ok(match style {
            "ACEScc_to_ACES2065-1" => Transform::Group(vec![
                Transform::Log { base: 2.0, neg: NegativeStyle::PassThru },
                Transform::Matrix { m: cm::rgb_to_rgb(&cm::ACES_AP1, &cm::ACES_AP0), offset: [0.0; 3] },
            ]),
            "ACEScct_to_ACES2065-1" => Transform::Group(vec![
                Transform::Exponent { gamma: [1.0; 3], neg: NegativeStyle::PassThru },
                Transform::Matrix { m: cm::rgb_to_rgb(&cm::ACES_AP1, &cm::ACES_AP0), offset: [0.0; 3] },
            ]),
            _ => Transform::Builtin(b),
        });
    }
    if let Some(t) = aces2::from_builtin_style(style) {
        return Ok(Transform::Builtin(Builtin::Aces2(t)));
    }
    Err(format!("unsupported OCIO builtin transform style: `{style}`"))
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

fn num(node: &Node, key: &str, default: f64) -> f64 {
    node.get(key).and_then(|n| n.as_f64()).unwrap_or(default)
}

fn matrix_from_list(v: &[f64]) -> Option<(cm::Mat3, [f64; 3])> {
    if v.len() == 9 {
        Some(([[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]], [0.0; 3]))
    } else if v.len() == 16 {
        Some((
            [[v[0], v[1], v[2]], [v[4], v[5], v[6]], [v[8], v[9], v[10]]],
            [v[3], v[7], v[11]],
        ))
    } else {
        None
    }
}

/// Read a per-channel value, accepting either a scalar or a 1-3 element list.
fn three(node: Option<&Node>, default: [f64; 3]) -> [f64; 3] {
    let Some(n) = node else { return default };
    if let Some(v) = n.as_f64() {
        return [v; 3];
    }
    match n.as_f64_list() {
        Some(list) if list.len() >= 3 => [list[0], list[1], list[2]],
        Some(list) if list.len() == 1 => [list[0]; 3],
        _ => default,
    }
}

/// Parse a transform node. `direction` is honoured by wrapping the result.
pub fn parse_transform(node: &Node) -> Result<Transform, String> {
    let tag = node
        .tag()
        .ok_or_else(|| "expected a tagged transform node".to_string())?;
    let inverse = match node.get("direction").and_then(|d| d.as_str()) {
        Some("inverse") => true,
        _ => false,
    };
    let inner = match tag {
        "MatrixTransform" => {
            // An empty `!<MatrixTransform> {}` is the identity, which OCIO
            // configs use for "no operation" view transforms.
            match node.get("matrix") {
                Some(m) => {
                    let list = m
                        .as_f64_list()
                        .ok_or_else(|| "MatrixTransform matrix is not a list".to_string())?;
                    let (m, offset) = matrix_from_list(&list).ok_or_else(|| {
                        format!("MatrixTransform needs 9 or 16 values, got {}", list.len())
                    })?;
                    Transform::Matrix { m, offset }
                }
                None => Transform::identity(),
            }
        }
        "ExponentTransform" => {
            let gamma = three(node.get("value"), [1.0; 3]);
            let neg = node
                .get("style")
                .and_then(|s| s.as_str())
                .map(NegativeStyle::parse)
                .unwrap_or(NegativeStyle::Mirror);
            Transform::Exponent { gamma, neg }
        }
        "ExponentWithLinearTransform" => {
            let gamma = three(node.get("gamma"), [1.0; 3]);
            let offset = three(node.get("offset"), [0.0; 3]);
            let neg = node
                .get("style")
                .and_then(|s| s.as_str())
                .map(NegativeStyle::parse)
                .unwrap_or(NegativeStyle::Mirror);
            Transform::ExponentWithLinear { gamma, offset, neg }
        }
        "LogTransform" => {
            let base = num(node, "base", 2.0);
            let neg = node
                .get("style")
                .and_then(|s| s.as_str())
                .map(NegativeStyle::parse)
                .unwrap_or(NegativeStyle::Mirror);
            Transform::Log { base, neg }
        }
        "RangeTransform" => {
            let min_in = node.get("min_in_value").and_then(|n| n.as_f64()).unwrap_or(0.0);
            let max_in = node.get("max_in_value").and_then(|n| n.as_f64()).unwrap_or(1.0);
            let min_out = node.get("min_out_value").and_then(|n| n.as_f64()).unwrap_or(0.0);
            let max_out = node.get("max_out_value").and_then(|n| n.as_f64()).unwrap_or(1.0);
            let clamp = node
                .get("style")
                .and_then(|s| s.as_str())
                .map(|s| s == "Clamp")
                .unwrap_or(false);
            Transform::Range { min_in, max_in, min_out, max_out, clamp }
        }
        "CDLTransform" => {
            let slope = three(node.get("slope"), [1.0; 3]);
            let offset = three(node.get("offset"), [0.0; 3]);
            let power = three(node.get("power"), [1.0; 3]);
            let sat = num(node, "sat", 1.0);
            Transform::Cdl { slope, offset, power, sat }
        }
        "GroupTransform" => {
            let children = node
                .get("children")
                .and_then(|c| c.as_seq())
                .ok_or_else(|| "GroupTransform without children".to_string())?;
            let mut list = Vec::with_capacity(children.len());
            for child in children {
                list.push(parse_transform(child)?);
            }
            Transform::Group(list)
        }
        "BuiltinTransform" => {
            let style = node
                .get("style")
                .and_then(|s| s.as_str())
                .ok_or_else(|| "BuiltinTransform without a style".to_string())?;
            builtin_from_style(style)?
        }
        other => return Err(format!("unsupported OCIO transform type: `!<{other}>`")),
    };
    Ok(if inverse { Transform::Inverse(Box::new(inner)) } else { inner })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::ocio::yaml;

    fn rgb(v: [f32; 3]) -> [f32; 3] {
        v
    }

    fn close(a: f32, b: f64, tol: f64) -> bool {
        (a as f64 - b).abs() <= tol
    }

    #[test]
    fn exponent_matches_ocio() {
        // OpenColorIO: ExponentTransform value=2.2, pass_thru.
        let t = Transform::Exponent { gamma: [2.2; 3], neg: NegativeStyle::PassThru };
        let mut v = rgb([0.18, 0.18, 0.18]);
        t.apply(&mut v);
        assert!(close(v[0], 0.02299321, 1e-7), "{v:?}");
        let mut v = rgb([-0.5, -0.5, -0.5]);
        t.apply(&mut v);
        assert!(close(v[0], -0.5, 1e-7), "{v:?}");
        let mut v = rgb([0.18, 0.18, 0.18]);
        t.apply_inverse(&mut v);
        assert!(close(v[0], 0.45865643, 1e-7), "{v:?}");
    }

    #[test]
    fn exponent_with_linear_matches_srgb() {
        let t = Transform::ExponentWithLinear {
            gamma: [2.4; 3],
            offset: [0.055; 3],
            neg: NegativeStyle::Mirror,
        };
        let mut v = rgb([0.18, 0.18, 0.18]);
        t.apply(&mut v);
        assert!(close(v[0], 0.02721178, 1e-7), "{v:?}");
        let mut v = rgb([0.01, 0.01, 0.01]);
        t.apply(&mut v);
        assert!(close(v[0], 0.0007739938, 1e-9), "{v:?}");
        let mut v = rgb([0.18, 0.18, 0.18]);
        t.apply_inverse(&mut v);
        assert!(close(v[0], 0.4613561, 1e-6), "{v:?}");
    }

    #[test]
    fn parses_matrix_with_inverse_direction() {
        let node = yaml::parse(
            "t: !<MatrixTransform> {matrix: [2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 1], direction: inverse}\n",
        )
        .unwrap();
        let t = parse_transform(node.get("t").unwrap()).unwrap();
        let mut v = rgb([4.0, 4.0, 4.0]);
        t.apply(&mut v);
        assert!(close(v[0], 2.0, 1e-6), "{v:?}");
    }

    #[test]
    fn unknown_builtin_reports_the_style() {
        let node = yaml::parse("t: !<BuiltinTransform> {style: NOPE}\n").unwrap();
        let err = parse_transform(node.get("t").unwrap()).unwrap_err();
        assert!(err.contains("NOPE"), "{err}");
    }
}
