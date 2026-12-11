//! Native ACES 2.0 output transforms.
//!
//! A direct port of the ACES 2.0 output transform reference implementation
//! (`aces-core`, Apache-2.0), covering the tone scale, the CAM16-derived JMh
//! appearance model, chroma compression and hue-dependent gamut compression.
//!
//! The reference derives a set of 360-entry hue tables at start-up; this port
//! builds the same tables once when a transform is constructed, then evaluates
//! per pixel with no further allocation.

use super::colorimetry as cm;
use super::transform::Transform;

const HUE_LIMIT: f64 = 360.0;
const TABLE_SIZE: usize = 360;
const TOTAL_TABLE_SIZE: usize = TABLE_SIZE + 2;
const BASE_INDEX: usize = 1;

const CUSP_CORNER_COUNT: usize = 6;
const TOTAL_CORNER_COUNT: usize = CUSP_CORNER_COUNT + 2;
const MAX_SORTED_CORNERS: usize = 2 * CUSP_CORNER_COUNT;

const REACH_CUSP_TOLERANCE: f64 = 1e-3;
const DISPLAY_CUSP_TOLERANCE: f64 = 1e-7;

const GAMMA_MINIMUM: f64 = 0.0;
const GAMMA_MAXIMUM: f64 = 5.0;
const GAMMA_SEARCH_STEP: f64 = 0.4;
const GAMMA_ACCURACY: f64 = 1e-5;

const REF_LUMINANCE: f64 = 100.0;
const L_A: f64 = 100.0;
const Y_B: f64 = 20.0;
const SURROUND: [f64; 3] = [0.9, 0.59, 0.9];

const J_SCALE: f64 = 100.0;
const CAM_NL_Y_REFERENCE: f64 = 100.0;
const CAM_NL_OFFSET: f64 = 0.2713 * CAM_NL_Y_REFERENCE;
const CAM_NL_SCALE: f64 = 4.0 * CAM_NL_Y_REFERENCE;

const CHROMA_COMPRESS: f64 = 2.4;
const CHROMA_COMPRESS_FACT: f64 = 3.3;
const CHROMA_EXPAND: f64 = 1.3;
const CHROMA_EXPAND_FACT: f64 = 0.69;
const CHROMA_EXPAND_THR: f64 = 0.5;

const SMOOTH_CUSPS: f64 = 0.12;
const SMOOTH_M: f64 = 0.27;
const CUSP_MID_BLEND: f64 = 1.3;
const FOCUS_GAIN_BLEND: f64 = 0.3;
const FOCUS_DISTANCE: f64 = 1.35;
const FOCUS_DISTANCE_SCALING: f64 = 1.75;
const COMPRESSION_THRESHOLD: f64 = 0.75;

const TEST_COUNT: usize = 5;
const TEST_POSITIONS: [f64; TEST_COUNT] = [0.01, 0.1, 0.5, 0.8, 0.99];

fn model_gamma() -> f64 {
    SURROUND[1] * (1.48 + (Y_B / REF_LUMINANCE).sqrt())
}

fn wrap_to_360(hue: f64) -> f64 {
    let y = hue % 360.0;
    if y < 0.0 {
        y + 360.0
    } else {
        y
    }
}

fn hue_position_in_uniform_table(hue: f64, table_size: usize) -> i64 {
    let wrapped = wrap_to_360(hue);
    (wrapped / HUE_LIMIT * table_size as f64) as i64
}

fn base_hue_for_position(i: usize, table_size: usize) -> f64 {
    i as f64 * HUE_LIMIT / table_size as f64
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Matrices are stored so that a plain matrix-vector product applies them.
fn vmul(v: [f64; 3], m: &cm::Mat3) -> [f64; 3] {
    cm::mat_vec(m, v)
}

fn transpose(m: &cm::Mat3) -> cm::Mat3 {
    [
        [m[0][0], m[1][0], m[2][0]],
        [m[0][1], m[1][1], m[2][1]],
        [m[0][2], m[1][2], m[2][2]],
    ]
}

// ---------------------------------------------------------------------------
// Tone scale
// ---------------------------------------------------------------------------

/// Tone-scale parameters.
///
/// `n` and `u_2` are only needed by `inverse`, which exists so an inverse
/// output transform can be built later; the forward path never reads them.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
struct TsParams {
    n: f64,
    n_r: f64,
    g: f64,
    t_1: f64,
    c_t: f64,
    s_2: f64,
    u_2: f64,
    m_2: f64,
    forward_limit: f64,
    log_peak: f64,
}

impl TsParams {
    fn new(peak_luminance: f64) -> TsParams {
        let n = peak_luminance;
        let n_r = 100.0;
        let g = 1.15;
        let c = 0.18;
        let c_d = 10.013;
        let w_g = 0.14;
        let t_1 = 0.04;
        let r_hit_min = 128.0;
        let r_hit_max = 896.0;

        let r_hit = r_hit_min
            + (r_hit_max - r_hit_min) * ((n / n_r).ln() / (10000.0f64 / 100.0).ln());
        let m_0 = n / n_r;
        let m_1 = 0.5 * (m_0 + (m_0 * (m_0 + 4.0 * t_1)).sqrt());
        let u = ((r_hit / m_1) / ((r_hit / m_1) + 1.0)).powf(g);
        let m = m_1 / u;
        let w_i = (n / 100.0).ln() / 2.0f64.ln();
        let c_t = c_d / n_r * (1.0 + w_i * w_g);
        let g_ip = 0.5 * (c_t + (c_t * (c_t + 4.0 * t_1)).sqrt());
        let g_ipp2 = -(m_1 * (g_ip / m).powf(1.0 / g)) / ((g_ip / m).powf(1.0 / g) - 1.0);
        let w_2 = c / g_ipp2;
        let s_2 = w_2 * m_1;
        let u_2 = ((r_hit / m_1) / ((r_hit / m_1) + w_2)).powf(g);
        let m_2 = m_1 / u_2;

        TsParams {
            n,
            n_r,
            g,
            t_1,
            c_t,
            s_2,
            u_2,
            m_2,
            forward_limit: 8.0 * r_hit,
            log_peak: (n / n_r).log10(),
        }
    }

    fn forward(&self, x: f64) -> f64 {
        let f = self.m_2 * (x.max(0.0) / (x + self.s_2)).powf(self.g);
        let h = (f * f / (f + self.t_1)).max(0.0);
        h * self.n_r
    }

    /// Inverse of `forward`, in cd/m². Used by the round-trip test and kept as
    /// the building block for an inverse display transform.
    #[allow(dead_code)]
    fn inverse(&self, y: f64) -> f64 {
        // `forward` returns absolute luminance, but the tone scale itself works
        // on values normalised to the 100 nit reference white.
        let z = (y / self.n_r)
            .max(0.0)
            .min(self.n / (self.u_2 * self.n_r));
        let h = (z + (z * (4.0 * self.t_1 + z)).sqrt()) / 2.0;
        self.s_2 / ((self.m_2 / h).powf(1.0 / self.g) - 1.0)
    }
}

// ---------------------------------------------------------------------------
// CAM16-derived appearance model
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct JmhParams {
    rgb_to_cam16_c: cm::Mat3,
    cam16_c_to_rgb: cm::Mat3,
    cone_to_aab: cm::Mat3,
    aab_to_cone: cm::Mat3,
    f_l_n: f64,
    cz: f64,
    inv_cz: f64,
    a_w_j: f64,
    inv_a_w_j: f64,
}

fn post_adaptation_fwd(v: f64) -> f64 {
    let abs_v = v.abs();
    let f_l_y = abs_v.powf(0.42);
    (f_l_y / (CAM_NL_OFFSET + f_l_y)).copysign(v)
}

fn post_adaptation_inv(v: f64) -> f64 {
    let ra_lim = v.abs().min(0.99);
    let f_l_y = (CAM_NL_OFFSET * ra_lim) / (1.0 - ra_lim);
    f_l_y.powf(1.0 / 0.42).copysign(v)
}

fn achromatic_to_j(a: f64, cz: f64) -> f64 {
    J_SCALE * a.powf(cz)
}

fn j_to_achromatic(j: f64, inv_cz: f64) -> f64 {
    (j * (1.0 / J_SCALE)).powf(inv_cz)
}

impl JmhParams {
    fn new(prims: &cm::Primaries) -> JmhParams {
        const CAM16_PRIMARIES: cm::Primaries = cm::Primaries::new(
            (0.8336, 0.1735),
            (2.3854, -1.4659),
            (0.087, -0.125),
            (0.333, 0.333),
        );
        let matrix_16 = cm::xyz_to_rgb(&CAM16_PRIMARIES);
        let base_cone_to_aab: cm::Mat3 = [
            [2.0, 1.0, 1.0 / 9.0],
            [1.0, -12.0 / 11.0, 1.0 / 9.0],
            [1.0 / 20.0, 1.0 / 11.0, -2.0 / 9.0],
        ];
        let rgb_to_xyz = cm::rgb_to_xyz(prims);
        let xyz_w = vmul([REF_LUMINANCE; 3], &rgb_to_xyz);
        let y_w = xyz_w[1];
        let rgb_w = vmul(xyz_w, &matrix_16);

        let k = 1.0 / (5.0 * L_A + 1.0);
        let k4 = k * k * k * k;
        let f_l = 0.2 * k4 * (5.0 * L_A)
            + 0.1 * (1.0 - k4).powf(2.0) * (5.0 * L_A).powf(1.0 / 3.0);
        let f_l_n = f_l / REF_LUMINANCE;
        let cz = model_gamma();
        let d_rgb = [
            f_l_n * y_w / rgb_w[0],
            f_l_n * y_w / rgb_w[1],
            f_l_n * y_w / rgb_w[2],
        ];
        let rgb_wc = [d_rgb[0] * rgb_w[0], d_rgb[1] * rgb_w[1], d_rgb[2] * rgb_w[2]];
        let rgb_aw = [
            post_adaptation_fwd(rgb_wc[0]),
            post_adaptation_fwd(rgb_wc[1]),
            post_adaptation_fwd(rgb_wc[2]),
        ];

        let mut cone_to_aab = base_cone_to_aab;
        for row in cone_to_aab.iter_mut() {
            for cell in row.iter_mut() {
                *cell *= CAM_NL_SCALE;
            }
        }
        let a_w = cone_to_aab[0][0] * rgb_aw[0]
            + cone_to_aab[1][0] * rgb_aw[1]
            + cone_to_aab[2][0] * rgb_aw[2];
        let a_w_j = post_adaptation_fwd(f_l);

        // CTL composes row-vector matrices as `A * B`; with column vectors the
        // equivalent is `B^T * A^T`, so the operands swap.
        let m1 = cm::mat_mul(&matrix_16, &rgb_to_xyz);
        let mut rgb_to_cam16 = m1;
        for row in rgb_to_cam16.iter_mut() {
            for cell in row.iter_mut() {
                *cell *= REF_LUMINANCE;
            }
        }
        // `MATRIX_RGB_to_CAM16_c = MATRIX_RGB_to_CAM16 * diag(D_RGB)`. The
        // reference builds its matrices in row-vector form, so transposed here
        // this scales row i by D_RGB[i].
        let mut scaled = rgb_to_cam16;
        for (i, row) in scaled.iter_mut().enumerate() {
            for cell in row.iter_mut() {
                *cell *= d_rgb[i];
            }
        }
        let rgb_to_cam16_c = scaled;

        let surround_scale = 43.0 * SURROUND[2];
        let cone_to_aab_n: cm::Mat3 = [
            [
                cone_to_aab[0][0] / a_w,
                cone_to_aab[0][1] * surround_scale,
                cone_to_aab[0][2] * surround_scale,
            ],
            [
                cone_to_aab[1][0] / a_w,
                cone_to_aab[1][1] * surround_scale,
                cone_to_aab[1][2] * surround_scale,
            ],
            [
                cone_to_aab[2][0] / a_w,
                cone_to_aab[2][1] * surround_scale,
                cone_to_aab[2][2] * surround_scale,
            ],
        ];

        JmhParams {
            rgb_to_cam16_c,
            cam16_c_to_rgb: cm::mat_inverse(&rgb_to_cam16_c).unwrap_or(cm::IDENTITY),
            cone_to_aab: transpose(&cone_to_aab_n),
            aab_to_cone: cm::mat_inverse(&transpose(&cone_to_aab_n)).unwrap_or(cm::IDENTITY),
            f_l_n,
            cz,
            inv_cz: 1.0 / cz,
            a_w_j,
            inv_a_w_j: 1.0 / a_w_j,
        }
    }

    fn rgb_to_aab(&self, rgb: [f64; 3]) -> [f64; 3] {
        let m = vmul(rgb, &self.rgb_to_cam16_c);
        let a = [
            post_adaptation_fwd(m[0]),
            post_adaptation_fwd(m[1]),
            post_adaptation_fwd(m[2]),
        ];
        vmul(a, &self.cone_to_aab)
    }

    fn aab_to_rgb(&self, aab: [f64; 3]) -> [f64; 3] {
        let a = vmul(aab, &self.aab_to_cone);
        let m = [
            post_adaptation_inv(a[0]),
            post_adaptation_inv(a[1]),
            post_adaptation_inv(a[2]),
        ];
        vmul(m, &self.cam16_c_to_rgb)
    }

    fn rgb_to_jmh(&self, rgb: [f64; 3]) -> [f64; 3] {
        let aab = self.rgb_to_aab(rgb);
        if aab[0] <= 0.0 {
            return [0.0, 0.0, 0.0];
        }
        let j = achromatic_to_j(aab[0], self.cz);
        let m = (aab[1] * aab[1] + aab[2] * aab[2]).sqrt();
        let h = wrap_to_360(aab[2].atan2(aab[1]).to_degrees());
        [j, m, h]
    }

    fn jmh_to_rgb(&self, jmh: [f64; 3]) -> [f64; 3] {
        let a = j_to_achromatic(jmh[0], self.inv_cz);
        let h_rad = jmh[2].to_radians();
        let aab = [a, jmh[1] * h_rad.cos(), jmh[1] * h_rad.sin()];
        self.aab_to_rgb(aab)
    }

    fn a_to_y(&self, a: f64) -> f64 {
        let ra = self.a_w_j * a;
        post_adaptation_inv(ra) / self.f_l_n
    }

    fn j_to_y(&self, j: f64) -> f64 {
        self.a_to_y(j_to_achromatic(j.abs(), self.inv_cz))
    }

    fn y_to_j(&self, y: f64) -> f64 {
        let ra = post_adaptation_fwd(y.abs() * self.f_l_n);
        achromatic_to_j(ra * self.inv_a_w_j, self.cz).copysign(y)
    }
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct OdtParams {
    peak_luminance: f64,
    input: JmhParams,
    reach: JmhParams,
    limit: JmhParams,
    ts: TsParams,
    limit_j_max: f64,
    model_gamma_inv: f64,
    table_reach_m: Vec<f64>,
    sat: f64,
    sat_thr: f64,
    compr: f64,
    chroma_compress_scale: f64,
    mid_j: f64,
    focus_dist: f64,
    lower_hull_gamma_inv: f64,
    table_hues: Vec<f64>,
    table_gamut_cusps: Vec<[f64; 3]>,
    table_upper_hull_gamma: Vec<f64>,
    hue_search_range: (i64, i64),
}

fn reach_m_from_table(h: f64, table: &[f64]) -> f64 {
    let base = hue_position_in_uniform_table(h, TABLE_SIZE);
    let t = h - base as f64;
    let i_lo = (base as usize) + BASE_INDEX;
    let i_hi = i_lo + 1;
    lerp(table[i_lo], table[i_hi], t)
}

fn toe(x: f64, limit: f64, k1_in: f64, k2_in: f64) -> f64 {
    if x > limit {
        return x;
    }
    let k2 = k2_in.max(0.001);
    let k1 = (k1_in * k1_in + k2 * k2).sqrt();
    let k3 = (limit + k1) / (limit + k2);
    let minus_b = k3 * x - k1;
    let minus_c = k2 * k3 * x;
    0.5 * (minus_b + (minus_b * minus_b + 4.0 * minus_c).sqrt())
}

fn chroma_compress_norm(h: f64, scale: f64) -> f64 {
    let hr = h.to_radians();
    let a = hr.cos();
    let b = hr.sin();
    let cos_hr2 = a * a - b * b;
    let sin_hr2 = 2.0 * a * b;
    let cos_hr3 = 4.0 * a * a * a - 3.0 * a;
    let sin_hr3 = 3.0 * b - 4.0 * b * b * b;
    let m = 11.34072 * a
        + 16.46899 * cos_hr2
        + 7.88380 * cos_hr3
        + 14.66441 * b
        - 6.37224 * sin_hr2
        + 9.19364 * sin_hr3
        + 77.12896;
    m * scale
}

fn smin_scaled(a: f64, b: f64, scale_reference: f64) -> f64 {
    let s = SMOOTH_CUSPS * scale_reference;
    if s <= 0.0 {
        return a.min(b);
    }
    let h = (s - (a - b).abs()).max(0.0) / s;
    a.min(b) - h * h * h * s * (1.0 / 6.0)
}

fn compute_compression_vector_slope(
    intersect_j: f64,
    focus_j: f64,
    limit_j_max: f64,
    slope_gain: f64,
) -> f64 {
    let direction_scalar = if intersect_j < focus_j {
        intersect_j
    } else {
        limit_j_max - intersect_j
    };
    direction_scalar * (intersect_j - focus_j) / (focus_j * slope_gain)
}

fn solve_j_intersect(j: f64, m: f64, focus_j: f64, max_j: f64, slope_gain: f64) -> f64 {
    let m_scaled = m / slope_gain;
    let a = m_scaled / focus_j;
    if j < focus_j {
        let b = 1.0 - m_scaled;
        let c = -j;
        let det = b * b - 4.0 * a * c;
        let root = det.max(0.0).sqrt();
        -2.0 * c / (b + root)
    } else {
        let b = -(1.0 + m_scaled + max_j * a);
        let c = max_j * m_scaled + j;
        let det = b * b - 4.0 * a * c;
        let root = det.max(0.0).sqrt();
        -2.0 * c / (b - root)
    }
}

fn estimate_boundary_m(
    j_axis_intersect: f64,
    slope: f64,
    inv_gamma: f64,
    j_max: f64,
    m_max: f64,
    j_reference: f64,
) -> f64 {
    let normalised_j = j_axis_intersect / j_reference;
    let shifted = j_reference * normalised_j.max(1e-12).powf(inv_gamma);
    let denom = j_max - slope * m_max;
    if denom.abs() < 1e-12 {
        0.0
    } else {
        shifted * m_max / denom
    }
}

#[allow(clippy::too_many_arguments)]
fn find_gamut_boundary_m(
    jm_cusp: [f64; 2],
    j_max: f64,
    gamma_top_inv: f64,
    gamma_bottom_inv: f64,
    j_intersect_source: f64,
    slope: f64,
    j_intersect_cusp: f64,
) -> f64 {
    let lower = estimate_boundary_m(
        j_intersect_source,
        slope,
        gamma_bottom_inv,
        jm_cusp[0],
        jm_cusp[1],
        j_intersect_cusp,
    );
    let f_j_intersect_cusp = j_max - j_intersect_cusp;
    let f_j_intersect_source = j_max - j_intersect_source;
    let f_jm_cusp_j = j_max - jm_cusp[0];
    let upper = estimate_boundary_m(
        f_j_intersect_source,
        -slope,
        gamma_top_inv,
        f_jm_cusp_j,
        jm_cusp[1],
        f_j_intersect_cusp,
    );
    smin_scaled(lower, upper, jm_cusp[1])
}

fn get_focus_gain(j: f64, analytical_threshold: f64, limit_j_max: f64, focus_dist: f64) -> f64 {
    let mut gain = limit_j_max * focus_dist;
    if j > analytical_threshold {
        let mut adjust =
            ((limit_j_max - analytical_threshold) / (limit_j_max - j).max(0.0001)).log10();
        adjust = adjust * adjust + 1.0;
        gain *= adjust;
    }
    gain
}

fn remap_m(m: f64, gamut_boundary_m: f64, reach_boundary_m: f64) -> f64 {
    if reach_boundary_m.abs() < 1e-12 {
        return m;
    }
    let boundary_ratio = gamut_boundary_m / reach_boundary_m;
    let proportion = boundary_ratio.max(COMPRESSION_THRESHOLD);
    let threshold = proportion * gamut_boundary_m;
    if m <= threshold || proportion >= 1.0 {
        return m;
    }
    let m_offset = m - threshold;
    let gamut_offset = gamut_boundary_m - threshold;
    let reach_offset = reach_boundary_m - threshold;
    let denom = (reach_offset / gamut_offset) - 1.0;
    if denom.abs() < 1e-12 {
        return m;
    }
    let scale = reach_offset / denom;
    let nd = m_offset / scale;
    threshold + scale * nd / (1.0 + nd)
}

fn compute_focus_j(cusp_j: f64, mid_j: f64, limit_j_max: f64) -> f64 {
    lerp(cusp_j, mid_j, (CUSP_MID_BLEND - (cusp_j / limit_j_max)).min(1.0))
}

fn cusp_from_table(h: f64, table: &[[f64; 3]]) -> [f64; 2] {
    let mut low_i: usize = 0;
    let mut high_i: usize = BASE_INDEX + TABLE_SIZE;
    let mut i = (hue_position_in_uniform_table(h, TABLE_SIZE) as usize) + BASE_INDEX;
    while low_i + 1 < high_i {
        if h > table[i][2] {
            low_i = i;
        } else {
            high_i = i;
        }
        i = (low_i + high_i) / 2;
        if i >= table.len() {
            break;
        }
    }
    let lo = table[high_i - 1];
    let hi = table[high_i];
    let denom = hi[2] - lo[2];
    let t = if denom.abs() < 1e-12 { 0.0 } else { (h - lo[2]) / denom };
    [lerp(lo[0], hi[0], t), lerp(lo[1], hi[1], t)]
}

fn lookup_hue_interval(h: f64, hues: &[f64], range: (i64, i64)) -> usize {
    let mut i = (BASE_INDEX as i64 + hue_position_in_uniform_table(h, TOTAL_TABLE_SIZE))
        .max(BASE_INDEX as i64) as usize;
    let mut i_lo = (BASE_INDEX as i64 + i as i64 + range.0).max(BASE_INDEX as i64) as usize;
    let mut i_hi = ((BASE_INDEX + TABLE_SIZE) as i64 + i as i64 + range.1)
        .min((BASE_INDEX + TABLE_SIZE) as i64) as usize;
    i_hi = i_hi.max(BASE_INDEX + 1);
    while i_lo + 1 < i_hi {
        if h > hues[i] {
            i_lo = i;
        } else {
            i_hi = i;
        }
        i = (i_lo + i_hi) / 2;
        if i >= hues.len() {
            break;
        }
    }
    i_hi.max(1)
}

// ---------------------------------------------------------------------------
// Transform
// ---------------------------------------------------------------------------

/// A resolved ACES 2.0 output transform.
#[derive(Clone, Debug)]
pub struct Aces2Output {
    params: Box<OdtParams>,
    /// Matrix from the limiting display primaries to CIE XYZ-D65.
    to_xyz: cm::Mat3,
}

fn generate_unit_cube_cusp_corners(corner: usize) -> [f64; 3] {
    let pick = |shift: usize| -> f64 {
        if (corner + shift) % CUSP_CORNER_COUNT < 3 {
            1.0
        } else {
            0.0
        }
    };
    [pick(1), pick(5), pick(3)]
}

fn find_reach_corners_table(reach: &JmhParams, p: &OdtParams) -> [[f64; 3]; TOTAL_CORNER_COUNT] {
    let limit_a = j_to_achromatic(p.limit_j_max, reach.inv_cz);
    let mut temp = [[0.0f64; 3]; CUSP_CORNER_COUNT];
    let mut min_index = 0usize;
    for i in 0..CUSP_CORNER_COUNT {
        let rgb_vector = generate_unit_cube_cusp_corners(i);
        let mut lower = 0.0f64;
        let mut upper = p.ts.forward_limit;
        while (upper - lower) > REACH_CUSP_TOLERANCE {
            let test = (lower + upper) / 2.0;
            let corner = [test * rgb_vector[0], test * rgb_vector[1], test * rgb_vector[2]];
            let a = reach.rgb_to_aab(corner)[0];
            if a < limit_a {
                lower = test;
            } else {
                upper = test;
            }
        }
        temp[i] = reach.rgb_to_jmh([
            upper * rgb_vector[0],
            upper * rgb_vector[1],
            upper * rgb_vector[2],
        ]);
        if temp[i][2] < temp[min_index][2] {
            min_index = i;
        }
    }
    let mut corners = [[0.0f64; 3]; TOTAL_CORNER_COUNT];
    for i in 0..CUSP_CORNER_COUNT {
        corners[i + 1] = temp[(i + min_index) % CUSP_CORNER_COUNT];
    }
    corners[0] = corners[CUSP_CORNER_COUNT];
    corners[CUSP_CORNER_COUNT + 1] = corners[1];
    corners[0][2] -= HUE_LIMIT;
    corners[CUSP_CORNER_COUNT + 1][2] += HUE_LIMIT;
    corners
}

fn build_limiting_corners(
    limit: &JmhParams,
    peak_luminance: f64,
) -> ([[f64; 3]; TOTAL_CORNER_COUNT], [[f64; 3]; TOTAL_CORNER_COUNT]) {
    let mut temp_rgb = [[0.0f64; 3]; CUSP_CORNER_COUNT];
    let mut temp_jmh = [[0.0f64; 3]; CUSP_CORNER_COUNT];
    let mut min_index = 0usize;
    let scale = peak_luminance / REF_LUMINANCE;
    for i in 0..CUSP_CORNER_COUNT {
        let c = generate_unit_cube_cusp_corners(i);
        temp_rgb[i] = [scale * c[0], scale * c[1], scale * c[2]];
        temp_jmh[i] = limit.rgb_to_jmh(temp_rgb[i]);
        if temp_jmh[i][2] < temp_jmh[min_index][2] {
            min_index = i;
        }
    }
    let mut rgb = [[0.0f64; 3]; TOTAL_CORNER_COUNT];
    let mut jmh = [[0.0f64; 3]; TOTAL_CORNER_COUNT];
    for i in 0..CUSP_CORNER_COUNT {
        rgb[i + 1] = temp_rgb[(i + min_index) % CUSP_CORNER_COUNT];
        jmh[i + 1] = temp_jmh[(i + min_index) % CUSP_CORNER_COUNT];
    }
    rgb[0] = rgb[CUSP_CORNER_COUNT];
    rgb[CUSP_CORNER_COUNT + 1] = rgb[1];
    jmh[0] = jmh[CUSP_CORNER_COUNT];
    jmh[CUSP_CORNER_COUNT + 1] = jmh[1];
    jmh[0][2] -= HUE_LIMIT;
    jmh[CUSP_CORNER_COUNT + 1][2] += HUE_LIMIT;
    (rgb, jmh)
}

fn extract_sorted_hues(
    reach: &[[f64; 3]; TOTAL_CORNER_COUNT],
    limit: &[[f64; 3]; TOTAL_CORNER_COUNT],
) -> Vec<f64> {
    let mut sorted = Vec::with_capacity(MAX_SORTED_CORNERS);
    let mut reach_idx = 1usize;
    let mut limit_idx = 1usize;
    while reach_idx < CUSP_CORNER_COUNT + 1 || limit_idx < CUSP_CORNER_COUNT + 1 {
        let reach_hue = reach[reach_idx][2];
        let limit_hue = limit[limit_idx][2];
        if (reach_hue - limit_hue).abs() < f64::EPSILON {
            sorted.push(reach_hue);
            reach_idx += 1;
            limit_idx += 1;
        } else if reach_hue < limit_hue {
            sorted.push(reach_hue);
            reach_idx += 1;
        } else {
            sorted.push(limit_hue);
            limit_idx += 1;
        }
    }
    sorted
}

fn build_hue_table(sorted_hues: &[f64]) -> Vec<f64> {
    let mut hue_table = vec![0.0f64; TOTAL_TABLE_SIZE];
    let ideal_spacing = TABLE_SIZE as f64 / HUE_LIMIT;
    let mut samples_count = [0i64; MAX_SORTED_CORNERS + 2];
    let mut last_idx: i64 = 0;
    let mut min_index: i64 = if sorted_hues.first().copied().unwrap_or(0.0) == 0.0 { 0 } else { 1 };

    for hue_idx in 0..sorted_hues.len() {
        let mut nominal_idx = ((sorted_hues[hue_idx] * ideal_spacing).round() as i64)
            .max(min_index)
            .min((TABLE_SIZE - 1) as i64);
        if last_idx == nominal_idx {
            if hue_idx > 1 && samples_count[hue_idx - 2] != (samples_count[hue_idx - 1] - 1) {
                samples_count[hue_idx - 1] -= 1;
            } else {
                nominal_idx += 1;
            }
        }
        samples_count[hue_idx] = nominal_idx.min((TABLE_SIZE - 1) as i64);
        min_index = nominal_idx;
        last_idx = min_index;
    }

    let mut total_samples: i64 = 0;
    let fill = |count: i64, lower: f64, upper: f64, total: i64, table: &mut Vec<f64>| {
        let delta = if count != 0 {
            (upper - lower) / count as f64
        } else {
            0.0
        };
        for i in 0..count.max(0) {
            let idx = (BASE_INDEX as i64 + total + i) as usize;
            if idx < table.len() {
                table[idx] = lower + i as f64 * delta;
            }
        }
    };

    fill(samples_count[0], 0.0, sorted_hues[0], total_samples, &mut hue_table);
    total_samples += samples_count[0];
    for i in 1..sorted_hues.len() {
        let samples = samples_count[i] - samples_count[i - 1];
        fill(samples, sorted_hues[i - 1], sorted_hues[i], total_samples, &mut hue_table);
        total_samples += samples;
    }
    let remaining = TABLE_SIZE as i64 - total_samples;
    fill(
        remaining,
        sorted_hues[sorted_hues.len() - 1],
        HUE_LIMIT,
        total_samples,
        &mut hue_table,
    );
    hue_table[0] = hue_table[BASE_INDEX + TABLE_SIZE - 1] - HUE_LIMIT;
    hue_table[BASE_INDEX + TABLE_SIZE] = hue_table[BASE_INDEX] + HUE_LIMIT;
    hue_table
}

fn find_display_cusp_for_hue(
    hue: f64,
    rgb_corners: &[[f64; 3]; TOTAL_CORNER_COUNT],
    jmh_corners: &[[f64; 3]; TOTAL_CORNER_COUNT],
    params: &JmhParams,
) -> [f64; 2] {
    let mut upper_corner = 1usize;
    let mut found = false;
    for i in 1..TOTAL_CORNER_COUNT {
        if jmh_corners[i][2] > hue {
            upper_corner = i;
            found = true;
            break;
        }
    }
    if !found {
        upper_corner = TOTAL_CORNER_COUNT - 1;
    }
    let lower_corner = upper_corner.saturating_sub(1);
    if (jmh_corners[lower_corner][2] - hue).abs() < f64::EPSILON {
        return [jmh_corners[lower_corner][0], jmh_corners[lower_corner][1]];
    }
    let cusp_lower = rgb_corners[lower_corner];
    let cusp_upper = rgb_corners[upper_corner];
    let mut lower_t = 0.0f64;
    let mut upper_t = 1.0f64;
    let mut jmh = [0.0f64; 3];
    while (upper_t - lower_t) > DISPLAY_CUSP_TOLERANCE {
        let sample_t = (lower_t + upper_t) / 2.0;
        let sample = [
            lerp(cusp_lower[0], cusp_upper[0], sample_t),
            lerp(cusp_lower[1], cusp_upper[1], sample_t),
            lerp(cusp_lower[2], cusp_upper[2], sample_t),
        ];
        jmh = params.rgb_to_jmh(sample);
        if jmh[2] < jmh_corners[lower_corner][2] {
            upper_t = sample_t;
        } else if jmh[2] >= jmh_corners[upper_corner][2] {
            lower_t = sample_t;
        } else if jmh[2] > hue {
            upper_t = sample_t;
        } else {
            lower_t = sample_t;
        }
    }
    [jmh[0], jmh[1]]
}

fn build_cusp_table(
    hue_table: &[f64],
    rgb_corners: &[[f64; 3]; TOTAL_CORNER_COUNT],
    jmh_corners: &[[f64; 3]; TOTAL_CORNER_COUNT],
    params: &JmhParams,
) -> Vec<[f64; 3]> {
    let mut table = vec![[0.0f64; 3]; TOTAL_TABLE_SIZE];
    for i in BASE_INDEX..TOTAL_TABLE_SIZE {
        let hue = hue_table[i];
        let jm = find_display_cusp_for_hue(hue, rgb_corners, jmh_corners, params);
        table[i] = [jm[0], jm[1] * (1.0 + SMOOTH_M * SMOOTH_CUSPS), hue];
    }
    table[0] = [table[TABLE_SIZE][0], table[TABLE_SIZE][1], hue_table[0]];
    table[BASE_INDEX + TABLE_SIZE] = [
        table[BASE_INDEX][0],
        table[BASE_INDEX][1],
        hue_table[BASE_INDEX + TABLE_SIZE],
    ];
    table
}

fn make_reach_m_table(params: &JmhParams, limit_j_max: f64) -> Vec<f64> {
    let mut table = vec![0.0f64; TOTAL_TABLE_SIZE];
    for i in 0..TABLE_SIZE {
        let hue = base_hue_for_position(i, TABLE_SIZE);
        let search_range = 50.0;
        let search_maximum = 1300.0;
        let mut low = 0.0f64;
        let mut high = low + search_range;
        let mut outside = false;
        while !outside && high < search_maximum {
            let rgb = params.jmh_to_rgb([limit_j_max, high, hue]);
            outside = rgb.iter().any(|v| *v < 0.0);
            if !outside {
                low = high;
                high += search_range;
            }
        }
        while high - low > 1e-2 {
            let sample_m = (high + low) / 2.0;
            let rgb = params.jmh_to_rgb([limit_j_max, sample_m, hue]);
            if rgb.iter().any(|v| *v < 0.0) {
                high = sample_m;
            } else {
                low = sample_m;
            }
        }
        table[i + BASE_INDEX] = high;
    }
    table[0] = table[TABLE_SIZE];
    table[BASE_INDEX + TABLE_SIZE] = table[BASE_INDEX];
    table
}

fn evaluate_gamma_fit(
    jm_cusp: [f64; 2],
    test_jmh: &[[f64; 3]],
    j_intersect_source: &[f64],
    slopes: &[f64],
    j_intersect_cusp: &[f64],
    top_gamma_inv: f64,
    p: &OdtParams,
) -> bool {
    let luminance_limit = p.peak_luminance / REF_LUMINANCE;
    for t in 0..TEST_COUNT {
        let approx_limit_m = find_gamut_boundary_m(
            jm_cusp,
            p.limit_j_max,
            top_gamma_inv,
            p.lower_hull_gamma_inv,
            j_intersect_source[t],
            slopes[t],
            j_intersect_cusp[t],
        );
        let approx_limit_j = j_intersect_source[t] + slopes[t] * approx_limit_m;
        let rgb = p.limit.jmh_to_rgb([approx_limit_j, approx_limit_m, test_jmh[t][2]]);
        if !rgb.iter().any(|v| *v > luminance_limit) {
            return false;
        }
    }
    true
}

fn make_upper_hull_gamma_table(cusps: &[[f64; 3]], p: &OdtParams) -> Vec<f64> {
    let mut table = vec![0.0f64; TOTAL_TABLE_SIZE];
    for i in BASE_INDEX..BASE_INDEX + TABLE_SIZE {
        let hue = cusps[i][2];
        let jm_cusp = [cusps[i][0], cusps[i][1]];
        let analytical_threshold = lerp(jm_cusp[0], p.limit_j_max, FOCUS_GAIN_BLEND);
        let focus_j = compute_focus_j(jm_cusp[0], p.mid_j, p.limit_j_max);

        let mut test_jmh = [[0.0f64; 3]; TEST_COUNT];
        let mut j_intersect_source = [0.0f64; TEST_COUNT];
        let mut slopes = [0.0f64; TEST_COUNT];
        let mut j_intersect_cusp = [0.0f64; TEST_COUNT];
        for t in 0..TEST_COUNT {
            let test_j = lerp(jm_cusp[0], p.limit_j_max, TEST_POSITIONS[t]);
            let slope_gain = get_focus_gain(test_j, analytical_threshold, p.limit_j_max, p.focus_dist);
            let ji = solve_j_intersect(test_j, jm_cusp[1], focus_j, p.limit_j_max, slope_gain);
            let slope =
                compute_compression_vector_slope(ji, focus_j, p.limit_j_max, slope_gain);
            let jc = solve_j_intersect(jm_cusp[0], jm_cusp[1], focus_j, p.limit_j_max, slope_gain);
            test_jmh[t] = [test_j, jm_cusp[1], hue];
            j_intersect_source[t] = ji;
            slopes[t] = slope;
            j_intersect_cusp[t] = jc;
        }

        let mut low = GAMMA_MINIMUM;
        let mut high = low + GAMMA_SEARCH_STEP;
        let mut outside = false;
        while !outside && high < GAMMA_MAXIMUM {
            let found = evaluate_gamma_fit(
                jm_cusp,
                &test_jmh,
                &j_intersect_source,
                &slopes,
                &j_intersect_cusp,
                1.0 / high,
                p,
            );
            if !found {
                low = high;
                high += GAMMA_SEARCH_STEP;
            } else {
                outside = true;
            }
        }
        while (high - low) > GAMMA_ACCURACY {
            let test_gamma = (high + low) / 2.0;
            let found = evaluate_gamma_fit(
                jm_cusp,
                &test_jmh,
                &j_intersect_source,
                &slopes,
                &j_intersect_cusp,
                1.0 / test_gamma,
                p,
            );
            if found {
                high = test_gamma;
            } else {
                low = test_gamma;
            }
        }
        table[i] = 1.0 / high;
    }
    table[0] = table[TABLE_SIZE];
    table[TABLE_SIZE + BASE_INDEX] = table[BASE_INDEX];
    table
}

fn determine_hue_search_range(hues: &[f64]) -> (i64, i64) {
    let lower_padding = 0i64;
    let upper_padding = 1i64;
    let mut range = (lower_padding, upper_padding);
    for i in BASE_INDEX..BASE_INDEX + TABLE_SIZE {
        let pos = hue_position_in_uniform_table(hues[i], TOTAL_TABLE_SIZE);
        let delta = i as i64 - pos;
        range.0 = range.0.min(delta + lower_padding);
        range.1 = range.1.max(delta + upper_padding);
    }
    range
}

impl OdtParams {
    fn new(peak_luminance: f64, limiting: &cm::Primaries) -> OdtParams {
        let ts = TsParams::new(peak_luminance);
        let input = JmhParams::new(&cm::ACES_AP0);
        let reach = JmhParams::new(&cm::ACES_AP1);
        let limit = JmhParams::new(limiting);
        let limit_j_max = input.y_to_j(peak_luminance);
        let mut p = OdtParams {
            peak_luminance,
            input,
            reach,
            limit,
            ts,
            limit_j_max,
            model_gamma_inv: 1.0 / model_gamma(),
            table_reach_m: Vec::new(),
            sat: 0.0,
            sat_thr: 0.0,
            compr: 0.0,
            chroma_compress_scale: 0.0,
            mid_j: 0.0,
            focus_dist: 0.0,
            lower_hull_gamma_inv: 0.0,
            table_hues: Vec::new(),
            table_gamut_cusps: Vec::new(),
            table_upper_hull_gamma: Vec::new(),
            hue_search_range: (0, 1),
        };
        p.table_reach_m = make_reach_m_table(&p.reach, p.limit_j_max);
        p.sat = (CHROMA_EXPAND - (CHROMA_EXPAND * CHROMA_EXPAND_FACT) * p.ts.log_peak).max(0.2);
        p.sat_thr = CHROMA_EXPAND_THR / peak_luminance;
        p.compr = CHROMA_COMPRESS + (CHROMA_COMPRESS * CHROMA_COMPRESS_FACT) * p.ts.log_peak;
        p.chroma_compress_scale = (0.03379 * peak_luminance).powf(0.30596) - 0.45135;
        p.mid_j = p.input.y_to_j(p.ts.c_t * REF_LUMINANCE);
        p.focus_dist = FOCUS_DISTANCE + FOCUS_DISTANCE * FOCUS_DISTANCE_SCALING * p.ts.log_peak;
        let lower_hull_gamma = 1.14 + 0.07 * p.ts.log_peak;
        p.lower_hull_gamma_inv = 1.0 / lower_hull_gamma;

        let reach_corners = find_reach_corners_table(&p.reach, &p);
        let (limit_rgb, limit_jmh) = build_limiting_corners(&p.limit, p.peak_luminance);
        let sorted = extract_sorted_hues(&reach_corners, &limit_jmh);
        let hue_table = build_hue_table(&sorted);
        p.table_gamut_cusps = build_cusp_table(&hue_table, &limit_rgb, &limit_jmh, &p.limit);
        p.table_hues = p.table_gamut_cusps.iter().map(|c| c[2]).collect();
        p.table_upper_hull_gamma = make_upper_hull_gamma_table(&p.table_gamut_cusps, &p);
        p.hue_search_range = determine_hue_search_range(&p.table_hues);
        p
    }
}

impl Aces2Output {
    /// Build an output transform for the given peak luminance and display primaries.
    pub fn new(peak_luminance: f64, limiting: &cm::Primaries) -> Aces2Output {
        let params = Box::new(OdtParams::new(peak_luminance, limiting));
        let to_xyz = cm::rgb_to_xyz(limiting);
        Aces2Output { params, to_xyz }
    }

    fn clamp_ap0_to_ap1(&self, aces: [f64; 3]) -> [f64; 3] {
        let to_ap1 = cm::rgb_to_rgb(&cm::ACES_AP0, &cm::ACES_AP1);
        let from_ap1 = cm::rgb_to_rgb(&cm::ACES_AP1, &cm::ACES_AP0);
        let ap1 = cm::mat_vec(&to_ap1, aces);
        let limit = self.params.ts.forward_limit;
        let clamped = [ap1[0].clamp(0.0, limit), ap1[1].clamp(0.0, limit), ap1[2].clamp(0.0, limit)];
        cm::mat_vec(&from_ap1, clamped)
    }

    fn tonemap_and_compress(&self, jmh: [f64; 3], p: &OdtParams) -> [f64; 3] {
        let linear = p.input.j_to_y(jmh[0]) / REF_LUMINANCE;
        let tonemapped_y = p.ts.forward(linear);
        let j_ts = p.input.y_to_j(tonemapped_y);

        let j = jmh[0];
        let m = jmh[1];
        let h = jmh[2];
        let mut m_compr = m;
        if m != 0.0 {
            let n_j = j_ts / p.limit_j_max;
            let sn_j = (1.0 - n_j).max(0.0);
            let m_norm = chroma_compress_norm(h, p.chroma_compress_scale);
            let limit =
                n_j.max(0.0).powf(p.model_gamma_inv) * reach_m_from_table(h, &p.table_reach_m) / m_norm;
            let toe_limit = limit - 0.001;
            let toe_sn_j_sat = sn_j * p.sat;
            let toe_sqrt = (n_j * n_j + p.sat_thr).sqrt();
            let toe_n_j_compr = n_j * p.compr;
            let mut value = m * (j_ts / j.max(1e-12)).powf(p.model_gamma_inv);
            value /= m_norm;
            value = limit - toe(limit - value, toe_limit, toe_sn_j_sat, toe_sqrt);
            value = toe(value, limit, toe_n_j_compr, sn_j);
            m_compr = value * m_norm;
        }
        [j_ts, m_compr, h]
    }

    fn gamut_compress(&self, jmh: [f64; 3], p: &OdtParams) -> [f64; 3] {
        let j = jmh[0];
        let m = jmh[1];
        let h = jmh[2];
        if j <= 0.0 {
            return [0.0, 0.0, h];
        }
        if m < 0.0 || j > p.limit_j_max {
            return [j, 0.0, h];
        }
        let i_hi = lookup_hue_interval(h, &p.table_hues, p.hue_search_range);
        let t = h - p.table_hues[i_hi - 1];
        let jm_cusp = cusp_from_table(h, &p.table_gamut_cusps);
        let gamma_top_inv = lerp(
            p.table_upper_hull_gamma[i_hi - 1],
            p.table_upper_hull_gamma[i_hi],
            t,
        );
        let focus_j = compute_focus_j(jm_cusp[0], p.mid_j, p.limit_j_max);
        let analytical_threshold = lerp(jm_cusp[0], p.limit_j_max, FOCUS_GAIN_BLEND);

        let slope_gain = get_focus_gain(j, analytical_threshold, p.limit_j_max, p.focus_dist);
        let j_intersect_source = solve_j_intersect(j, m, focus_j, p.limit_j_max, slope_gain);
        let gamut_slope =
            compute_compression_vector_slope(j_intersect_source, focus_j, p.limit_j_max, slope_gain);
        let j_intersect_cusp =
            solve_j_intersect(jm_cusp[0], jm_cusp[1], focus_j, p.limit_j_max, slope_gain);
        let gamut_boundary_m = find_gamut_boundary_m(
            jm_cusp,
            p.limit_j_max,
            gamma_top_inv,
            p.lower_hull_gamma_inv,
            j_intersect_source,
            gamut_slope,
            j_intersect_cusp,
        );
        if gamut_boundary_m <= 0.0 {
            return [j, 0.0, h];
        }
        let reach_max_m = reach_m_from_table(h, &p.table_reach_m);
        let reach_boundary_m = estimate_boundary_m(
            j_intersect_source,
            gamut_slope,
            p.model_gamma_inv,
            p.limit_j_max,
            reach_max_m,
            p.limit_j_max,
        );
        let remapped = remap_m(m, gamut_boundary_m, reach_boundary_m);
        [j_intersect_source + remapped * gamut_slope, remapped, h]
    }

    /// Evaluate the transform on a scene-referred ACES2065-1 pixel.
    pub fn apply(&self, rgb: &mut [f32; 3]) {
        let p = &self.params;
        let aces = self.clamp_ap0_to_ap1([rgb[0] as f64, rgb[1] as f64, rgb[2] as f64]);
        let jmh = p.input.rgb_to_jmh(aces);
        let tonemapped = self.tonemap_and_compress(jmh, p);
        let compressed = self.gamut_compress(tonemapped, p);
        let out = p.limit.jmh_to_rgb(compressed);
        let xyz = cm::mat_vec(&self.to_xyz, out);
        for i in 0..3 {
            rgb[i] = xyz[i] as f32;
        }
    }
}

/// Resolve an ACES 2.0 builtin style into a transform.
///
/// Styles are `ACES-OUTPUT - ACES2065-1_to_CIE-XYZ-D65 - <preset>_2.0`.
pub fn from_builtin_style(style: &str) -> Option<Aces2Output> {
    if !style.contains("ACES-OUTPUT") || !style.contains("_2.0") {
        return None;
    }
    // Preset names encode the peak luminance and the limiting primaries.
    let (peak, prims): (f64, &cm::Primaries) = if style.contains("SDR-100nit-REC709") {
        (100.0, &cm::REC709)
    } else if style.contains("SDR-100nit-P3-D65") {
        (100.0, &cm::DISPLAY_P3)
    } else if style.contains("HDR-1000nit-REC2020") {
        (1000.0, &cm::REC2020)
    } else if style.contains("HDR-1000nit-P3-D65") {
        (1000.0, &cm::DISPLAY_P3)
    } else if style.contains("HDR-108nit-P3-D65") {
        (108.0, &cm::DISPLAY_P3)
    } else if style.contains("HDR-300nit-P3-D65") {
        (300.0, &cm::DISPLAY_P3)
    } else if style.contains("HDR-500nit-P3-D65") {
        (500.0, &cm::DISPLAY_P3)
    } else if style.contains("HDR-500nit-REC2020") {
        (500.0, &cm::REC2020)
    } else if style.contains("HDR-2000nit-P3-D65") {
        (2000.0, &cm::DISPLAY_P3)
    } else if style.contains("HDR-2000nit-REC2020") {
        (2000.0, &cm::REC2020)
    } else if style.contains("HDR-4000nit-P3-D65") {
        (4000.0, &cm::DISPLAY_P3)
    } else if style.contains("HDR-4000nit-REC2020") {
        (4000.0, &cm::REC2020)
    } else {
        return None;
    };
    Some(Aces2Output::new(peak, prims))
}

/// Keep the `Transform` import used so the module reads as a peer of the others.
#[allow(dead_code)]
fn _assert_transform_used(_t: &Transform) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(t: &Aces2Output, input: [f32; 3], expected: [f64; 3], tol: f64) {
        let mut v = input;
        t.apply(&mut v);
        for i in 0..3 {
            assert!(
                (v[i] as f64 - expected[i]).abs() <= tol,
                "input {input:?} channel {i}: got {} expected {}",
                v[i],
                expected[i]
            );
        }
    }

    /// Reference values captured from OpenColorIO 2.6 with optimisation disabled.
    #[test]
    fn sdr_rec709_matches_ocio() {
        let t = Aces2Output::new(100.0, &cm::REC709);
        check(&t, [0.18, 0.18, 0.18], [0.09504484, 0.09999931, 0.10890500], 2e-6);
        check(&t, [1.0, 1.0, 1.0], [0.43489602, 0.45756587, 0.49831563], 2e-6);
        check(&t, [4.0, 4.0, 4.0], [0.74815285, 0.78715152, 0.85725355], 2e-6);
        check(&t, [0.5, 0.25, 0.75], [0.27299678, 0.17460488, 0.45535609], 2e-6);
        check(&t, [0.8, 0.2, 0.1], [0.40736565, 0.23591274, 0.07750701], 2e-6);
        check(&t, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0], 1e-9);
    }

    #[test]
    fn sdr_p3_matches_ocio() {
        let t = Aces2Output::new(100.0, &cm::DISPLAY_P3);
        check(&t, [0.18, 0.18, 0.18], [0.09504484, 0.09999935, 0.10890500], 2e-6);
        check(&t, [0.05, 0.02, 0.01], [0.01246416, 0.00699609, 0.00117805], 2e-6);
        check(&t, [0.9, 0.3, 0.15], [0.43888658, 0.28898939, 0.12037439], 2e-6);
    }

    #[test]
    fn hdr_1000nit_matches_ocio() {
        let p3 = Aces2Output::new(1000.0, &cm::DISPLAY_P3);
        check(&p3, [0.18, 0.18, 0.18], [0.13792573, 0.14511554, 0.15803915], 3e-6);
        check(&p3, [1.0, 1.0, 1.0], [1.01284122, 1.06563866, 1.16054153], 3e-6);
        check(&p3, [0.9, 0.3, 0.15], [0.84173906, 0.53136528, 0.19368818], 3e-6);

        let r2020 = Aces2Output::new(1000.0, &cm::REC2020);
        check(&r2020, [0.18, 0.18, 0.18], [0.13792579, 0.14511554, 0.15803914], 3e-6);
    }

    /// A neutral scene value must stay neutral through the whole pipeline: the
    /// result is CIE XYZ-D65, so the channels follow the D65 white ratios.
    #[test]
    fn neutral_stays_neutral() {
        let t = Aces2Output::new(100.0, &cm::REC709);
        let mut v = [0.18f32, 0.18, 0.18];
        t.apply(&mut v);
        // 18% grey lands on 10 nits, i.e. Y = 0.1 in these units.
        assert!((v[1] as f64 - 0.1).abs() < 1e-5, "{v:?}");
        assert!((v[0] as f64 / v[1] as f64 - 0.95046).abs() < 1e-3, "{v:?}");
        assert!((v[2] as f64 / v[1] as f64 - 1.08906).abs() < 1e-3, "{v:?}");
    }

    #[test]
    fn cam16_round_trips() {
        let p = JmhParams::new(&cm::ACES_AP0);
        for v in [[0.18f64, 0.18, 0.18], [0.5, 0.25, 0.75], [0.01, 0.02, 0.03]] {
            let back = p.jmh_to_rgb(p.rgb_to_jmh(v));
            for i in 0..3 {
                assert!((back[i] - v[i]).abs() < 1e-9, "{v:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn unknown_style_is_rejected() {
        assert!(from_builtin_style("ACES-OUTPUT - nonsense_2.0").is_none());
        assert!(from_builtin_style("NOT-ACES").is_none());
        assert!(from_builtin_style(
            "ACES-OUTPUT - ACES2065-1_to_CIE-XYZ-D65 - SDR-100nit-REC709_2.0"
        )
        .is_some());
    }

    /// The tone scale is the only part of the output transform that is
    /// analytically invertible, so it is the part worth pinning: a broken
    /// inverse would silently break any future inverse display transform.
    #[test]
    fn tone_scale_round_trips() {
        for peak in [100.0f64, 1000.0, 4000.0] {
            let t = TsParams::new(peak);
            for x in [0.001f64, 0.01, 0.18, 1.0, 8.0, 40.0] {
                let y = t.forward(x);
                let back = t.inverse(y);
                assert!(
                    (back - x).abs() <= x * 1e-6 + 1e-9,
                    "peak {peak}: {x} -> {y} -> {back}"
                );
            }
        }
    }
}
