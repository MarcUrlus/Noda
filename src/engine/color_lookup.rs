//! Natron-style Color Lookup curve engine.
//!
//! Each channel owns a monotone 1D spline stored in its parameter as JSON of
//! `[[source, target], ...]` pairs. Curves are evaluated into small LUTs once
//! per render, then sampled per pixel so a full-resolution frame stays cheap.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::Image;

pub const CURVE_KEYS: [&str; 5] = [
    "curve_master",
    "curve_red",
    "curve_green",
    "curve_blue",
    "curve_alpha",
];
pub const CURVE_LABELS: [&str; 5] = ["master", "red", "green", "blue", "alpha"];
pub const IDENTITY_JSON: &str = r#"[[0.0,0.0,"bezier"],[1.0,1.0,"bezier"]]"#;
/// Minimum source-space separation kept between neighbouring curve points.
/// Endpoints use the same rule, so moving one cannot cross its neighbour.
pub const CURVE_POINT_GAP: f32 = 1e-3;

/// Interpolation from a curve point towards the next one.
/// Legacy two-number JSON is read as `Bezier`, so old projects become smooth
/// curve points without a migration step.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CurveInterp {
    #[default]
    Bezier,
    Linear,
}

impl CurveInterp {
    pub fn label(self) -> &'static str {
        match self {
            CurveInterp::Bezier => "Bezier",
            CurveInterp::Linear => "Linear",
        }
    }
}

/// A single control point. New points serialise as `[x, y, "bezier"]`; the
/// older compact `[x, y]` form is still accepted on load.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct CurvePoint(pub f32, pub f32, pub CurveInterp);

impl<'de> Deserialize<'de> for CurvePoint {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Pair(f32, f32),
            Triple(f32, f32, CurveInterp),
        }
        match Repr::deserialize(deserializer)? {
            Repr::Pair(x, y) => Ok(CurvePoint::new(x, y)),
            Repr::Triple(x, y, interp) => {
                Ok(CurvePoint(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0), interp))
            }
        }
    }
}

impl CurvePoint {
    pub fn new(x: f32, y: f32) -> Self {
        CurvePoint(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0), CurveInterp::Bezier)
    }

    pub fn with_interp(x: f32, y: f32, interp: CurveInterp) -> Self {
        CurvePoint(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0), interp)
    }
}

/// A monotone cubic curve through an ordered set of control points.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    points: Vec<CurvePoint>,
}

impl Curve {
    pub fn identity() -> Self {
        Curve {
            points: vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)],
        }
    }

    pub fn from_points(points: Vec<CurvePoint>) -> Self {
        let mut points = points;
        if points.len() < 2 {
            return Self::identity();
        }
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        points.dedup_by(|a, b| (a.0 - b.0).abs() < CURVE_POINT_GAP);
        if points.len() < 2 {
            return Self::identity();
        }
        // Source positions are part of the curve: an endpoint moved towards
        // the middle clips the LUT outside its domain instead of snapping back
        // to the border. Only ordering and the 0..1 domain are enforced.
        Curve { points }
    }

    /// Source-coordinate limits for a point, keeping it inside the domain and
    /// clear of its neighbours. Both endpoints are movable; interior points
    /// stay between the two adjacent ones.
    pub fn point_x_bounds(&self, index: usize) -> (f32, f32) {
        if index >= self.points.len() {
            return (0.0, 1.0);
        }
        let lo = if index == 0 {
            0.0
        } else {
            self.points[index - 1].0 + CURVE_POINT_GAP
        };
        let hi = if index + 1 == self.points.len() {
            1.0
        } else {
            self.points[index + 1].0 - CURVE_POINT_GAP
        };
        if lo <= hi {
            (lo, hi)
        } else {
            let mid = (lo + hi) * 0.5;
            (mid, mid)
        }
    }

    /// Clamp a proposed source coordinate to the point's allowed range.
    pub fn clamp_point_x(&self, index: usize, x: f32) -> f32 {
        let (lo, hi) = self.point_x_bounds(index);
        x.clamp(lo, hi)
    }

    pub fn from_json(text: &str) -> Self {
        let parsed: Result<Vec<CurvePoint>, _> = serde_json::from_str(text);
        match parsed {
            Ok(points) => Self::from_points(points),
            Err(_) => Self::identity(),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.points)
            .unwrap_or_else(|_| IDENTITY_JSON.to_string())
    }

    pub fn points(&self) -> &[CurvePoint] {
        &self.points
    }

    pub fn points_mut(&mut self) -> &mut Vec<CurvePoint> {
        &mut self.points
    }

    pub fn is_identity(&self) -> bool {
        self.points.len() == 2
            && (self.points[0].0 - 0.0).abs() < 1e-5
            && (self.points[0].1 - 0.0).abs() < 1e-5
            && (self.points[1].0 - 1.0).abs() < 1e-5
            && (self.points[1].1 - 1.0).abs() < 1e-5
    }

    /// Fritsch-Carlson tangents keep the spline monotone between points, so a
    /// lifted midtone never creates an unwanted overshoot near the highlights.
    pub fn eval(&self, x: f32) -> f32 {
        if self.points.len() < 2 {
            return x.clamp(0.0, 1.0);
        }
        let x = x.clamp(0.0, 1.0);
        let n = self.points.len();
        let mut i = 0;
        while i + 2 < n && self.points[i + 1].0 < x {
            i += 1;
        }
        let p0 = self.points[i];
        let p1 = self.points[i + 1];
        let span = (p1.0 - p0.0).max(1e-6);
        let t = ((x - p0.0) / span).clamp(0.0, 1.0);
        if p0.2 == CurveInterp::Linear {
            return p0.1 + (p1.1 - p0.1) * t;
        }

        let secant = |k: usize| -> f32 {
            let a = self.points[k];
            let b = self.points[k + 1];
            (b.1 - a.1) / (b.0 - a.0).max(1e-6)
        };
        let tangent = |k: usize| -> f32 {
            if k == 0 {
                return secant(0);
            }
            if k + 1 >= n {
                return secant(n - 2);
            }
            let a = secant(k - 1);
            let b = secant(k);
            if a * b <= 0.0 {
                0.0
            } else {
                2.0 * a * b / (a + b)
            }
        };
        let m0 = tangent(i);
        let m1 = tangent(i + 1);
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        (h00 * p0.1 + h10 * span * m0 + h01 * p1.1 + h11 * span * m1).clamp(0.0, 1.0)
    }

    /// Sample the curve into a small table once per render.
    pub fn lut(&self, size: usize) -> Vec<f32> {
        let size = size.max(2);
        (0..size)
            .map(|i| self.eval(i as f32 / (size - 1) as f32))
            .collect()
    }
}

/// Sample a curve LUT with linear interpolation.
pub fn sample_lut(lut: &[f32], x: f32) -> f32 {
    if lut.len() < 2 {
        return x.clamp(0.0, 1.0);
    }
    let x = x.clamp(0.0, 1.0);
    let scaled = x * (lut.len() - 1) as f32;
    let i = scaled.floor() as usize;
    if i + 1 >= lut.len() {
        return lut[lut.len() - 1];
    }
    let f = scaled - i as f32;
    lut[i] + (lut[i + 1] - lut[i]) * f
}

fn lerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

/// Convert the old black/mid/white/tint knobs into editable curves so saved
/// projects keep their look when they are migrated to the curve model.
pub fn legacy_curves(
    black: [f32; 4],
    mid: [f32; 2],
    white: [f32; 4],
    tint: [f32; 4],
) -> [String; 5] {
    let mut curves: [String; 5] = std::array::from_fn(|_| IDENTITY_JSON.to_string());
    for c in 0..4 {
        let curve = Curve::from_points(vec![
            CurvePoint::new(0.0, black[c]),
            CurvePoint::new(mid[0], mid[1] + tint[c]),
            CurvePoint::new(1.0, white[c]),
        ]);
        curves[c + 1] = curve.to_json();
    }
    curves
}

/// Apply five editable curves to a premultiplied linear image.
///
/// `enabled` follows the order master/R/G/B/A. `master_mode` selects
/// per-channel mapping (0) or luminance-ratio mapping (1); `luma_math` picks
/// the Rec.709/Rec.601 weights for that ratio.
#[allow(clippy::too_many_arguments)]
pub fn render(
    img: &Image,
    curve_json: &[String; 5],
    enabled: [bool; 5],
    range_min: f32,
    range_max: f32,
    master_mode: usize,
    luma_math: usize,
    clamp_black: bool,
    clamp_white: bool,
    unpremult: bool,
    mix: f32,
) -> Image {
    let mut out = Image::new(img.w, img.h);
    let span = (range_max - range_min).abs().max(1e-4);
    let luts: Vec<Vec<f32>> = curve_json
        .iter()
        .map(|json| Curve::from_json(json).lut(1024))
        .collect();
    let weights = if luma_math == 1 {
        [0.299, 0.587, 0.114]
    } else {
        [0.2126, 0.7152, 0.0722]
    };
    let mix = mix.clamp(0.0, 1.0);

    out.px
        .par_chunks_mut(img.w)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, dst) in row.iter_mut().enumerate() {
                let src = img.px[y * img.w + x];
                let alpha = src[3].max(0.0);
                let mut straight = if unpremult && alpha > 1e-5 {
                    [src[0] / alpha, src[1] / alpha, src[2] / alpha, src[3]]
                } else {
                    src
                };

                let normalise = |v: f32| ((v - range_min) / span).clamp(0.0, 1.0);
                let denormalise = |v: f32| range_min + v * span;

                if enabled[0] {
                    if master_mode == 1 {
                        let luma = straight[0] * weights[0]
                            + straight[1] * weights[1]
                            + straight[2] * weights[2];
                        let mapped = denormalise(sample_lut(&luts[0], normalise(luma)));
                        let scale = if luma.abs() > 1e-5 { mapped / luma } else { 0.0 };
                        for c in 0..3 {
                            straight[c] *= scale;
                        }
                        straight[3] = denormalise(sample_lut(&luts[0], normalise(straight[3])));
                    } else {
                        for c in 0..4 {
                            straight[c] = denormalise(sample_lut(&luts[0], normalise(straight[c])));
                        }
                    }
                }

                for c in 0..4 {
                    if enabled[c + 1] {
                        straight[c] =
                            denormalise(sample_lut(&luts[c + 1], normalise(straight[c])));
                    }
                }

                if clamp_black {
                    for v in &mut straight {
                        *v = v.max(0.0);
                    }
                }
                if clamp_white {
                    for v in &mut straight {
                        *v = v.min(1.0);
                    }
                }

                if unpremult {
                    let out_alpha = straight[3].max(0.0);
                    straight[0] *= out_alpha;
                    straight[1] *= out_alpha;
                    straight[2] *= out_alpha;
                }
                *dst = lerp(src, straight, mix);
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(v: [f32; 4]) -> Image {
        Image::filled(1, 1, v)
    }

    fn identity_json() -> [String; 5] {
        std::array::from_fn(|_| Curve::identity().to_json())
    }

    #[test]
    fn curve_json_round_trips_and_rejects_broken_input() {
        let curve = Curve::from_points(vec![
            CurvePoint::new(0.0, 0.0),
            CurvePoint::new(0.4, 0.8),
            CurvePoint::new(1.0, 1.0),
        ]);
        let restored = Curve::from_json(&curve.to_json());
        assert_eq!(restored, curve);
        assert!(Curve::from_json("not json").is_identity());
        assert!(Curve::from_json("[[0.5,0.5]]").is_identity());
    }

    #[test]
    fn legacy_curve_points_load_as_bezier_and_new_points_are_bezier() {
        let legacy = Curve::from_json("[[0.0,0.0],[0.5,0.8],[1.0,1.0]]");
        assert!(legacy
            .points()
            .iter()
            .all(|p| p.2 == CurveInterp::Bezier));
        assert!(CurvePoint::new(0.2, 0.4).2 == CurveInterp::Bezier);
        assert!(Curve::identity().to_json().contains("bezier"));
    }

    #[test]
    fn linear_curve_points_evaluate_straight_between_points() {
        let curve = Curve::from_points(vec![
            CurvePoint::with_interp(0.0, 0.0, CurveInterp::Linear),
            CurvePoint::with_interp(0.5, 0.8, CurveInterp::Linear),
            CurvePoint::new(1.0, 1.0),
        ]);
        assert!((curve.eval(0.25) - 0.4).abs() < 1e-5);
    }

    #[test]
    fn monotone_curve_passes_through_its_points() {
        let curve = Curve::from_points(vec![
            CurvePoint::new(0.0, 0.0),
            CurvePoint::new(0.5, 0.8),
            CurvePoint::new(1.0, 1.0),
        ]);
        assert!((curve.eval(0.5) - 0.8).abs() < 1e-5);
        assert!((curve.eval(0.25) - curve.eval(0.24)).abs() < 0.05);
        assert!(curve.eval(0.75) >= curve.eval(0.5));
    }

    #[test]
    fn identity_curves_leave_the_image_unchanged() {
        let src = pixel([0.2, 0.4, 0.6, 0.8]);
        let out = render(
            &src,
            &identity_json(),
            [true, true, true, true, true],
            0.0,
            1.0,
            0,
            0,
            false,
            false,
            false,
            1.0,
        );
        for (got, want) in out.px[0].iter().zip(src.px[0].iter()) {
            assert!((got - want).abs() < 1e-5, "{} != {}", got, want);
        }
    }

    #[test]
    fn channel_curves_touch_only_enabled_channels() {
        let src = pixel([0.25, 0.25, 0.25, 1.0]);
        let mut curves = identity_json();
        // Give green a lifted midpoint while the others stay linear.
        let green = Curve::from_points(vec![
            CurvePoint::new(0.0, 0.0),
            CurvePoint::new(0.5, 0.9),
            CurvePoint::new(1.0, 1.0),
        ]);
        curves[2] = green.to_json();
        let out = render(
            &src,
            &curves,
            [false, false, true, false, false],
            0.0,
            1.0,
            0,
            0,
            false,
            false,
            false,
            1.0,
        );
        let p = out.px[0];
        assert!((p[0] - 0.25).abs() < 1e-4);
        assert!((p[2] - 0.25).abs() < 1e-4);
        assert!(p[1] > 0.5, "green should be lifted");
    }

    #[test]
    fn range_and_clamps_are_applied_in_display_space() {
        let src = pixel([0.5, 0.5, 0.5, 1.0]);
        let mut curves = identity_json();
        // In a 0..2 range the sample 0.5 sits at curve position 0.25.
        curves[1] = Curve::from_points(vec![
            CurvePoint::new(0.0, 0.0),
            CurvePoint::new(0.25, 0.5),
            CurvePoint::new(1.0, 1.0),
        ])
        .to_json();
        let out = render(
            &src,
            &curves,
            [false, true, false, false, false],
            0.0,
            2.0,
            0,
            0,
            false,
            true,
            false,
            1.0,
        );
        assert!(
            (out.px[0][0] - 1.0).abs() < 1e-3,
            "curve target 0.5 maps back to 1.0 in a 0..2 range"
        );
    }

    #[test]
    fn endpoint_source_positions_survive_json_round_trip() {
        let curve = Curve::from_points(vec![
            CurvePoint::new(0.15, 0.1),
            CurvePoint::new(0.5, 0.8),
            CurvePoint::new(0.85, 0.9),
        ]);
        assert_eq!(curve.points()[0].0, 0.15);
        assert_eq!(curve.points().last().unwrap().0, 0.85);
        assert_eq!(Curve::from_json(&curve.to_json()), curve);
    }

    #[test]
    fn moved_endpoints_clip_the_curve_outside_their_domain() {
        let curve = Curve::from_points(vec![
            CurvePoint::new(0.2, 0.25),
            CurvePoint::new(0.8, 0.75),
        ]);
        assert!((curve.eval(0.0) - 0.25).abs() < 1e-5);
        assert!((curve.eval(0.2) - 0.25).abs() < 1e-5);
        assert!((curve.eval(0.8) - 0.75).abs() < 1e-5);
        assert!((curve.eval(0.95) - 0.75).abs() < 1e-5);
    }

    #[test]
    fn endpoint_moves_cannot_cross_their_neighbours() {
        let curve = Curve::from_points(vec![
            CurvePoint::new(0.0, 0.0),
            CurvePoint::new(0.4, 0.5),
            CurvePoint::new(1.0, 1.0),
        ]);
        assert_eq!(curve.clamp_point_x(0, 0.9), 0.4 - CURVE_POINT_GAP);
        assert_eq!(curve.clamp_point_x(2, 0.1), 0.4 + CURVE_POINT_GAP);
        assert_eq!(curve.clamp_point_x(0, -1.0), 0.0);
        assert_eq!(curve.clamp_point_x(2, 2.0), 1.0);
        let mut moved = curve.clone();
        moved.points_mut()[2].0 = moved.clamp_point_x(2, 0.65);
        assert!(moved.points().windows(2).all(|p| p[0].0 < p[1].0));
    }
}
