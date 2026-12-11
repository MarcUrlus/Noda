# Behaviour-only specification: 2D and planar tracking

## 1. Purpose

Implement a deterministic 2D feature tracker and a small planar transform
solver for Noda's native `Tracking2D` and `PlanarTracker` nodes. The module
must reproduce Noda's public file format, option order and user-visible
behaviour. It must be written from this specification alone.

Do not read the previous implementation, any transcript, any version snapshot,
or any external source. Do not fetch web pages.

## 2. Required public API

The rest of Noda expects exactly these items. Names and signatures are part of
the project's Rust API and file-format compatibility.

```rust
pub const TRACK_COORD_MIN: f32 = -1.0;
pub const TRACK_COORD_MAX: f32 = 2.0;
pub fn clamp_track_position(p: [f32; 2]) -> [f32; 2];

pub const TRACK2D_MODE_OPTIONS: &[&str] = &[
    "Path", "Steady", "Affine", "Affine Steady",
    "Remove Jitter", "Add Jitter", "None",
];
pub mod motion {
    pub const PATH: usize = 0;
    pub const STEADY: usize = 1;
    pub const AFFINE: usize = 2;
    pub const AFFINE_STEADY: usize = 3;
    pub const REMOVE_JITTER: usize = 4;
    pub const ADD_JITTER: usize = 5;
    pub const NONE: usize = 6;
}

pub const TRACK2D_SCORE_OPTIONS: &[&str] = &["SSD", "SAD", "NCC", "ZNCC"];
pub(crate) mod metric {
    pub const SSD: usize = 0;
    pub const SAD: usize = 1;
    pub const NCC: usize = 2;
    pub const ZNCC: usize = 3;
}

pub const TRACK2D_REF_OPTIONS: &[&str] = &["Reference Frame", "Previous Frame"];
pub const TRACK2D_MODEL_OPTIONS: &[&str] = &[
    "Translation", "Trans + Rot", "Trans + Scale",
    "Trans + Rot + Scale", "Affine", "Perspective",
];
pub const TRACK2D_ACTION_OPTIONS: &[&str] = &[
    "Hold", "Continue", "Adapt", "Extrapolate", "Stop",
];
pub const PLANAR_MODE_OPTIONS: &[&str] = &["Corner Pin", "Stabilize", "Translate"];

pub enum TrackDirection { Backward, Forward, Both }

pub struct Match {
    pub pos: [f32; 2],
    pub score: f32,
    pub stop: bool,
    pub held: bool,
}

pub enum LowConfidenceAction { Hold, Continue, Adapt, Extrapolate, Stop }
impl LowConfidenceAction {
    pub fn from_index(index: usize) -> Self; // unknown -> Hold
}

pub struct PatternOptions {
    pub pattern_radius: [usize; 2],
    pub search_half: [usize; 2],
    pub predict: f32,
    pub min_score: f32,
    pub min_margin: f32,
    pub score: usize,
    pub action: usize,
    pub blur: f32,
    pub ref_mode: usize,
}

pub struct PatternTracker;
impl PatternTracker {
    pub fn new(reference: &Image, points: &[[f32; 2]], opts: PatternOptions) -> Self;
    pub fn set_positions(&mut self, positions: &[[f32; 2]], velocities: Option<&[[f32; 2]]>);
    pub fn step(&mut self, previous: &Image, current: &Image, opts: PatternOptions) -> Vec<Match>;
}

#[cfg(test)]
pub fn track_fixed_patterns(
    reference: &Image,
    previous: &Image,
    current: &Image,
    reference_points: &[[f32; 2]],
    last_points: &[[f32; 2]],
    velocities: &mut Vec<[f32; 2]>,
    opts: PatternOptions,
) -> Vec<Match>;

pub fn planar_grid(quad: &[[f32; 2]; 4], count: usize) -> Vec<[f32; 2]>;
pub fn homography(src: &[[f32; 2]], dst: &[[f32; 2]]) -> Option<[[f64; 3]; 3]>;
pub fn apply_homography(h: &[[f64; 3]; 3], p: [f32; 2]) -> [f32; 2];
pub fn invert_homography(h: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]>;

pub struct TrackModel {
    pub matrix: [[f64; 3]; 3],
    pub inliers: usize,
    pub total: usize,
}
impl TrackModel { pub fn apply(&self, p: [f32; 2]) -> [f32; 2]; }

pub fn effective_model(model: usize, count: usize) -> usize;
pub fn fit_track_model(
    reference: &[[f32; 2]],
    current: &[[f32; 2]],
    dim: [usize; 2],
    model: usize,
) -> Option<TrackModel>;
pub fn fit_planar(
    start_grid: &[[f32; 2]],
    matches: &[Match],
    start_quad: [[f32; 2]; 4],
    min_score: f32,
) -> (Vec<[f32; 2]>, [[f32; 2]; 4]);
```

`Image` is defined in `crate::engine` with public fields `w: usize`,
`h: usize`, `px: Vec<[f32; 4]>`, `channels`, and a bilinear
`sample(x: f32, y: f32, wrap: bool) -> [f32; 4]` method. Coordinates passed to
`sample` are pixel centres. Use clamped sampling when a template crosses the
edge; do not return transparent black for an out-of-frame template sample.

## 3. Coordinate spaces

- Public track positions are normalised: `(0,0)` is top-left, `(1,1)` is
  bottom-right of the visible frame.
- Normalised positions may extend one image dimension beyond either edge.
  `clamp_track_position` clamps each component to `[-1.0, 2.0]` and replaces
  non-finite input with `0.5`.
- Analysis uses pixel coordinates derived from the image dimensions:
  `px = normalised * max(w - 1, 1)` and the inverse.
- Pattern and search settings supplied by callers are full window widths and
  are converted to radii before reaching this module.

## 4. Template extraction

- Extract an axis-aligned RGB patch centred on a point, with separate
  horizontal and vertical radius.
- Unpremultiply RGB by alpha when alpha is greater than `1e-4`; otherwise treat
  the sample as black with weight zero.
- Give each sample a weight of 1 when alpha is greater than `1e-4`, otherwise 0.
- Clamp sampling coordinates to the image bounds. Weighted totals of zero are
  valid and must produce a zero score rather than a division by zero.
- Optional pre-blur is a separable Gaussian applied to the RGB image before
  template extraction. Sigma is `opts.blur`; non-positive sigma means no blur.
  Kernel radius should be bounded relative to sigma so analysis stays fast.

## 5. Score modes

All modes operate on the weighted RGB samples of a candidate patch versus the
reference patch. Let `n` be the number of valid weighted samples and `c` the
number of colour channels.

- `SSD`: `1 - sum(w * (candidate - template)^2) / (n * c)`, clamped to `[0,1]`.
- `SAD`: `1 - sum(w * |candidate - template|) / (n * c)`, clamped to `[0,1]`.
- `NCC`: `sum(a*b) / sqrt(sum(a^2) * sum(b^2))`, range approximately `[-1,1]`.
- `ZNCC`: the same correlation after subtracting each patch's weighted mean.

Here `a` and `b` are the flattened weighted RGB vectors. For NCC and ZNCC a
zero denominator yields score 0. Higher scores are always better.

## 6. Search behaviour

- The tracker is stateful. `new` captures templates at the supplied reference
  points. `set_positions` seeds the current positions and optional per-point
  velocities. `step` matches `current` and returns one `Match` per point.
- Use a coarse-to-fine image pyramid when the pattern is wide enough to remain
  identifiable at reduced resolution; at most three levels. Narrow patterns
  must not create extra levels.
- The search centre is the previous position plus `predict` times the last
  measured velocity. `predict` is clamped to `[0,1]`.
- Search a rectangular window of half-widths `search_half` around the centre.
- Reject a candidate unless its score is at least `min_score`.
- Reject a candidate unless it beats the best distinct alternative by at
  least `min_margin`. A distinct alternative is a peak separated enough in
  pixel space that it is not a neighbouring sample of the same peak.
- If a match is rejected, retry once with a search window four times wider.
  If still rejected, use the confidence action from `action`.
- Refine the winning integer peak with a local parabola in each axis to obtain
  sub-pixel position. Never move more than half a pixel in this refinement.
- `ref_mode = 0` keeps the original reference template for every frame.
  `ref_mode = 1` re-samples the template from the previously analysed image,
  which follows gradual changes but may drift.
- A previous frame whose dimensions differ from `current` must be ignored for
  template resampling and pyramid reuse.

## 7. Confidence actions

Index mapping is the order of `TRACK2D_ACTION_OPTIONS`.

- `Hold`: reuse the last accepted position and mark `held = true`.
- `Continue`: keep searching from the predicted position without marking held.
- `Adapt`: accept the best candidate below `min_score` only if its score is
  plausible; otherwise hold.
- `Extrapolate`: advance by the last velocity and mark `held = true`.
- `Stop`: reuse the last position, set `stop = true` and `held = true`.

`Match::score` should report the score actually obtained, even for held
matches, so callers can distinguish a weak match from a failed one.

## 8. Transform fitting

- `fit_track_model` fits a 3x3 homogeneous matrix mapping reference pixel
  coordinates to current pixel coordinates.
- Model indices match `TRACK2D_MODEL_OPTIONS`: translation, similarity,
  scale-only-with-translation, full similarity, affine, projective.
- Use a robust estimator so one drifting correspondence cannot dominate.
  Tolerance is in pixels: `clamp(min(w,h) * 0.004, 1.5, 6.0)`.
- `effective_model` degrades a requested model when there are too few points:
  translation needs 1, affine needs 3, projective needs 4, all others need 2.
- Degenerate fits must degrade to the next simpler model rather than fail.
- `inliers` counts correspondences that agreed with the final fit; `total`
  counts supplied correspondences.
- `homography` requires at least four correspondences and returns `None` for
  degenerate systems. `invert_homography` returns `None` for a singular or
  non-finite matrix.
- `fit_planar` uses only measured, high-score matches to define the warp.
  Held predictions remain in the returned grid but must not define the matrix.
  It falls back through projective, affine, similarity and translation as
  available points allow.

## 9. Determinism and tests

The implementation must be deterministic for identical inputs. It must not
depend on wall-clock time, random seeds or iteration order of hash maps.

Write unit tests for:

1. A bright square translated by 12 px is recovered within one pixel.
2. A uniform brightness change still tracks when `ZNCC` is selected.
3. A decoy patch with nearly the same score does not pull the track.
4. A point moved off-frame and back remains within the allowed coordinate range.
5. `homography` and `invert_homography` round-trip four non-collinear points.
6. `effective_model(5, 2)` degrades to a similarity model.
7. A low-confidence `Stop` action sets both `stop` and `held`.
8. `planar_grid` returns `count * count` points in row-major order.

Existing Noda tests must continue to pass after the module is swapped.
