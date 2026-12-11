//! Colour primaries, matrices and transfer functions used by the OCIO engine.
//!
//! Matrices are derived from chromaticities the same way OCIO and the ACES
//! reference implementation derive them, so results agree with the reference
//! implementations to float precision rather than to the precision of a
//! rounded literal table.

/// Row-major 3x3 matrix.
pub type Mat3 = [[f64; 3]; 3];

pub const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

pub fn mat_mul(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut out = [[0.0f64; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    out
}

pub fn mat_vec(m: &Mat3, v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

pub fn mat_inverse(m: &Mat3) -> Option<Mat3> {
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
    let inv = 1.0 / det;
    Some([
        [(e * i - f * h) * inv, (c * h - b * i) * inv, (b * f - c * e) * inv],
        [(f * g - d * i) * inv, (a * i - c * g) * inv, (c * d - a * f) * inv],
        [(d * h - e * g) * inv, (b * g - a * h) * inv, (a * e - b * d) * inv],
    ])
}

/// A set of RGB primaries plus the white point they are referenced to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Primaries {
    pub red: (f64, f64),
    pub green: (f64, f64),
    pub blue: (f64, f64),
    pub white: (f64, f64),
}

impl Primaries {
    pub const fn new(
        red: (f64, f64),
        green: (f64, f64),
        blue: (f64, f64),
        white: (f64, f64),
    ) -> Self {
        Self { red, green, blue, white }
    }
}

pub const ACES_AP0: Primaries =
    Primaries::new((0.7347, 0.2653), (0.0, 1.0), (0.0001, -0.0770), (0.32168, 0.33767));
pub const ACES_AP1: Primaries =
    Primaries::new((0.713, 0.293), (0.165, 0.830), (0.128, 0.044), (0.32168, 0.33767));
pub const REC709: Primaries =
    Primaries::new((0.64, 0.33), (0.30, 0.60), (0.15, 0.06), (0.3127, 0.3290));
pub const DISPLAY_P3: Primaries =
    Primaries::new((0.680, 0.320), (0.265, 0.690), (0.150, 0.060), (0.3127, 0.3290));
pub const P3_DCI: Primaries =
    Primaries::new((0.680, 0.320), (0.265, 0.690), (0.150, 0.060), (0.314, 0.351));
pub const REC2020: Primaries =
    Primaries::new((0.708, 0.292), (0.170, 0.797), (0.131, 0.046), (0.3127, 0.3290));
pub const ADOBE_RGB: Primaries =
    Primaries::new((0.64, 0.33), (0.21, 0.71), (0.15, 0.06), (0.3127, 0.3290));

pub const WHITE_D60: (f64, f64) = (0.32168, 0.33767);
pub const WHITE_D65: (f64, f64) = (0.3127, 0.3290);

fn xy_to_xyz(xy: (f64, f64)) -> [f64; 3] {
    let (x, y) = xy;
    [x / y, 1.0, (1.0 - x - y) / y]
}

/// RGB-to-XYZ for a primary set, normalised so RGB (1,1,1) maps to its white point.
pub fn rgb_to_xyz(p: &Primaries) -> Mat3 {
    let r = xy_to_xyz(p.red);
    let g = xy_to_xyz(p.green);
    let b = xy_to_xyz(p.blue);
    let m: Mat3 = [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]];
    let w = xy_to_xyz(p.white);
    let inv = match mat_inverse(&m) {
        Some(v) => v,
        None => return IDENTITY,
    };
    let s = mat_vec(&inv, w);
    [
        [m[0][0] * s[0], m[0][1] * s[1], m[0][2] * s[2]],
        [m[1][0] * s[0], m[1][1] * s[1], m[1][2] * s[2]],
        [m[2][0] * s[0], m[2][1] * s[1], m[2][2] * s[2]],
    ]
}

pub fn xyz_to_rgb(p: &Primaries) -> Mat3 {
    mat_inverse(&rgb_to_xyz(p)).unwrap_or(IDENTITY)
}

/// Bradford chromatic adaptation between two white points.
pub fn bradford(src: (f64, f64), dst: (f64, f64)) -> Mat3 {
    const B: Mat3 = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    let bi = mat_inverse(&B).unwrap_or(IDENTITY);
    let ws = mat_vec(&B, xy_to_xyz(src));
    let wd = mat_vec(&B, xy_to_xyz(dst));
    let mut scale = [[0.0f64; 3]; 3];
    for i in 0..3 {
        scale[i][i] = if ws[i].abs() > 1e-12 { wd[i] / ws[i] } else { 1.0 };
    }
    mat_mul(&mat_mul(&bi, &scale), &B)
}

/// Convert directly between two RGB spaces, adapting the white point.
pub fn rgb_to_rgb(src: &Primaries, dst: &Primaries) -> Mat3 {
    let to_xyz = rgb_to_xyz(src);
    let from_xyz = xyz_to_rgb(dst);
    let adapt = if (src.white.0 - dst.white.0).abs() > 1e-9 || (src.white.1 - dst.white.1).abs() > 1e-9
    {
        bradford(src.white, dst.white)
    } else {
        IDENTITY
    };
    mat_mul(&mat_mul(&from_xyz, &adapt), &to_xyz)
}

// ---------------------------------------------------------------------------
// Transfer functions
// ---------------------------------------------------------------------------

/// sRGB / Rec.709 piecewise EOTF (encoded value to linear).
pub fn srgb_to_linear(v: f64) -> f64 {
    let a = v.abs();
    let out = if a <= 0.04045 {
        a / 12.92
    } else {
        ((a + 0.055) / 1.055).powf(2.4)
    };
    out.copysign(v)
}

/// sRGB / Rec.709 piecewise OETF (linear to encoded value).
pub fn linear_to_srgb(v: f64) -> f64 {
    let a = v.abs();
    let out = if a <= 0.0031308 {
        a * 12.92
    } else {
        1.055 * a.powf(1.0 / 2.4) - 0.055
    };
    out.copysign(v)
}

/// Simple power law with sign mirrored for negatives.
pub fn gamma_encode(v: f64, gamma: f64) -> f64 {
    v.abs().powf(1.0 / gamma).copysign(v)
}

pub fn gamma_decode(v: f64, gamma: f64) -> f64 {
    v.abs().powf(gamma).copysign(v)
}

/// ST-2084 (PQ) OETF: linear luminance (1.0 = 10 000 nits) to encoded value.
pub fn linear_to_pq(v: f64) -> f64 {
    const M1: f64 = 2610.0 / 16384.0;
    const M2: f64 = 2523.0 / 4096.0 * 128.0;
    const C1: f64 = 3424.0 / 4096.0;
    const C2: f64 = 2413.0 / 4096.0 * 32.0;
    const C3: f64 = 2392.0 / 4096.0 * 32.0;
    let l = v.max(0.0).powf(M1);
    ((C1 + C2 * l) / (1.0 + C3 * l)).powf(M2)
}

/// ST-2084 (PQ) inverse OETF: encoded value to linear (1.0 = 10 000 nits).
pub fn pq_to_linear(v: f64) -> f64 {
    const M1: f64 = 2610.0 / 16384.0;
    const M2: f64 = 2523.0 / 4096.0 * 128.0;
    const C1: f64 = 3424.0 / 4096.0;
    const C2: f64 = 2413.0 / 4096.0 * 32.0;
    const C3: f64 = 2392.0 / 4096.0 * 32.0;
    let e = v.max(0.0).powf(1.0 / M2);
    let num = (e - C1).max(0.0);
    let den = C2 - C3 * e;
    if den <= 0.0 {
        0.0
    } else {
        (num / den).powf(1.0 / M1)
    }
}

/// ITU-R BT.2100 HLG OETF (scene linear 0..1 to encoded 0..1).
pub fn linear_to_hlg(v: f64) -> f64 {
    const A: f64 = 0.17883277;
    const B: f64 = 0.28466892;
    const C: f64 = 0.55991073;
    let a = v.abs();
    let out = if a <= 1.0 / 12.0 {
        (3.0 * a).sqrt()
    } else {
        A * (12.0 * a - B).ln() + C
    };
    out.copysign(v)
}

pub fn hlg_to_linear(v: f64) -> f64 {
    const A: f64 = 0.17883277;
    const B: f64 = 0.28466892;
    const C: f64 = 0.55991073;
    let a = v.abs();
    let out = if a <= 0.5 {
        a * a / 3.0
    } else {
        (((a - C) / A).exp() + B) / 12.0
    };
    out.copysign(v)
}

/// ACEScc log encoding, per S-2014-003.
pub fn linear_to_acescc(v: f64) -> f64 {
    const A: f64 = 9.72;
    const B: f64 = 17.52;
    if v <= 0.0 {
        (v - B) / 16.0
    } else if v < 2f64.powf(-15.0) {
        (2f64.ln() * v).log2() / 17.52 + 9.72 / 17.52
    } else {
        (v.log2() + A) / B
    }
}

pub fn acescc_to_linear(v: f64) -> f64 {
    const A: f64 = 9.72;
    const B: f64 = 17.52;
    if v <= -0.3013698630136986 {
        v * 16.0 + B
    } else if v < (A + 2f64.powf(-15.0).log2()) / B {
        (2f64.ln() * (v * B - A)).exp2()
    } else {
        (v * B - A).exp2()
    }
}

/// ACEScct log encoding with a linear toe, per S-2016-001.
pub fn linear_to_acescct(v: f64) -> f64 {
    const X_BRK: f64 = 0.0078125;
    const Y_BRK: f64 = 0.155251141552511;
    const A: f64 = 10.5402377416545;
    const B: f64 = 0.0729055341958355;
    if v <= X_BRK {
        A * v + B
    } else {
        (v.log2() + 9.72) / 17.52
    }
    .max(if v <= X_BRK { A * v + B } else { Y_BRK })
}

pub fn acescct_to_linear(v: f64) -> f64 {
    const Y_BRK: f64 = 0.155251141552511;
    const A: f64 = 10.5402377416545;
    const B: f64 = 0.0729055341958355;
    if v <= Y_BRK {
        (v - B) / A
    } else {
        (v * 17.52 - 9.72).exp2()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    /// Reference values captured from OpenColorIO 2.6 for
    /// `UTILITY - ACES-AP0_to_CIE-XYZ-D65_BFD`.
    #[test]
    fn ap0_to_xyz_d65_matches_ocio() {
        let m = mat_mul(&bradford(WHITE_D60, WHITE_D65), &rgb_to_xyz(&ACES_AP0));
        let w = mat_vec(&m, [1.0, 1.0, 1.0]);
        assert!(close(w[0], 0.950456, 1e-6), "{w:?}");
        assert!(close(w[1], 1.0, 1e-6), "{w:?}");
        assert!(close(w[2], 1.0890577, 1e-6), "{w:?}");

        let g = mat_vec(&m, [0.18, 0.18, 0.18]);
        assert!(close(g[0], 0.1710821, 1e-6), "{g:?}");
        assert!(close(g[1], 0.18, 1e-6), "{g:?}");
        assert!(close(g[2], 0.1960304, 1e-6), "{g:?}");

        let s = mat_vec(&m, [0.5, 0.25, 0.75]);
        assert!(close(s[0], 0.4804977, 1e-6), "{s:?}");
        assert!(close(s[1], 0.300897, 1e-6), "{s:?}");
        assert!(close(s[2], 0.8183551, 1e-6), "{s:?}");
    }

    /// Reference values captured from OpenColorIO 2.6 for
    /// `DISPLAY - CIE-XYZ-D65_to_sRGB - MIRROR NEGS`.
    #[test]
    fn xyz_to_srgb_matches_ocio() {
        let m = mat_mul(&xyz_to_rgb(&REC709), &IDENTITY);
        let enc = |v: [f64; 3]| {
            let lin = mat_vec(&m, v);
            [linear_to_srgb(lin[0]), linear_to_srgb(lin[1]), linear_to_srgb(lin[2])]
        };
        let a = enc([0.18, 0.18, 0.18]);
        assert!(close(a[0], 0.50307214, 1e-6), "{a:?}");
        assert!(close(a[1], 0.45005578, 1e-6), "{a:?}");
        assert!(close(a[2], 0.44114605, 1e-6), "{a:?}");

        let b = enc([1.0, 1.0, 1.0]);
        assert!(close(b[0], 1.08523262, 1e-6), "{b:?}");
        assert!(close(b[1], 0.97691149, 1e-6), "{b:?}");
        assert!(close(b[2], 0.95870739, 1e-6), "{b:?}");

        // Negative values must be mirrored, not clamped.
        let c = enc([0.01, 0.02, 0.03]);
        assert!(close(c[0], -0.11937069, 1e-6), "{c:?}");
    }

    /// Reference values captured from OpenColorIO 2.6 for
    /// `DISPLAY - CIE-XYZ-D65_to_DisplayP3`.
    #[test]
    fn xyz_to_display_p3_matches_ocio() {
        let m = xyz_to_rgb(&DISPLAY_P3);
        let lin = mat_vec(&m, [0.18, 0.18, 0.18]);
        assert!(close(linear_to_srgb(lin[0]), 0.49417859, 1e-6), "{lin:?}");
        assert!(close(linear_to_srgb(lin[1]), 0.45194185, 1e-6), "{lin:?}");
        assert!(close(linear_to_srgb(lin[2]), 0.44294643, 1e-6), "{lin:?}");
    }

    #[test]
    fn srgb_round_trips() {
        for v in [0.0, 0.002, 0.04, 0.18, 0.5, 1.0, 2.0] {
            assert!(close(linear_to_srgb(srgb_to_linear(v)), v, 1e-9), "{v}");
            assert!(close(srgb_to_linear(linear_to_srgb(v)), v, 1e-9), "{v}");
        }
    }

    #[test]
    fn pq_round_trips() {
        for v in [0.0, 0.001, 0.01, 0.1, 1.0] {
            assert!(close(pq_to_linear(linear_to_pq(v)), v, 1e-9), "{v}");
        }
        // 100 nits sits at PQ 0.5081.
        assert!(close(linear_to_pq(0.01), 0.5081, 1e-3));
    }

    #[test]
    fn aces_log_curves_round_trip() {
        for v in [0.001, 0.01, 0.18, 1.0, 4.0] {
            assert!(close(acescc_to_linear(linear_to_acescc(v)), v, 1e-6), "cc {v}");
            assert!(close(acescct_to_linear(linear_to_acescct(v)), v, 1e-6), "cct {v}");
        }
    }
}
