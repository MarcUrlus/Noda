//! Deterministic planar feature tracking and transform fitting.
//!
//! All public track positions live in normalised frame space: (0,0) is the
//! top-left corner and (1,1) the bottom-right corner. Pixel-space maths is
//! done internally so rotation and scale stay honest on non-square frames.

use super::Image;
use rayon::prelude::*;
use std::collections::HashMap;

pub const TRACK_COORD_MIN: f32 = -1.0;
pub const TRACK_COORD_MAX: f32 = 2.0;
/// Upper bound for Auto Track counts in both 2D and Camera Tracker nodes.
/// Large shots legitimately need 200-300 points; the old ceiling of 64 made
/// that impossible even though the matcher scales with the point count.
pub const MAX_AUTO_TRACKS: usize = 512;

/// Clamp a normalised position to the range the file format permits.
/// Non-finite components are replaced with the frame centre.
pub fn clamp_track_position(p: [f32; 2]) -> [f32; 2] {
    let mut out = [0.0f32; 2];
    for i in 0..2 {
        out[i] = if p[i].is_finite() {
            p[i].clamp(TRACK_COORD_MIN, TRACK_COORD_MAX)
        } else {
            0.5
        };
    }
    out
}

pub const TRACK2D_MODE_OPTIONS: &[&str] = &[
    "Path",
    "Steady",
    "Affine",
    "Affine Steady",
    "Remove Jitter",
    "Add Jitter",
    "None",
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

#[allow(dead_code)]
pub(crate) mod metric {
    pub const SSD: usize = 0;
    pub const SAD: usize = 1;
    pub const NCC: usize = 2;
    pub const ZNCC: usize = 3;
}

pub const TRACK2D_REF_OPTIONS: &[&str] = &["Reference Frame", "Previous Frame"];

pub const TRACK2D_MODEL_OPTIONS: &[&str] = &[
    "Translation",
    "Trans + Rot",
    "Trans + Scale",
    "Trans + Rot + Scale",
    "Affine",
    "Perspective",
];

pub const TRACK2D_ACTION_OPTIONS: &[&str] = &[
    "Hold",
    "Continue",
    "Adapt",
    "Extrapolate",
    "Stop",
];

pub const PLANAR_MODE_OPTIONS: &[&str] =
    &["Corner Pin", "Stabilize", "Translate", "Track Only"];

/// `Track Only` is appended so previously saved mode indices keep their old
/// meaning. New planar trackers default to it: they expose the homography to
/// Roto and Transform exports without warping their own input by mistake.
pub mod planar_mode {
    pub const CORNER_PIN: usize = 0;
    pub const STABILIZE: usize = 1;
    pub const TRANSLATE: usize = 2;
    pub const TRACK_ONLY: usize = 3;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackDirection {
    Backward,
    Forward,
    Both,
}

#[derive(Clone, Copy, Debug)]
pub struct Match {
    pub pos: [f32; 2],
    pub score: f32,
    pub stop: bool,
    pub held: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LowConfidenceAction {
    Hold,
    Continue,
    Adapt,
    Extrapolate,
    Stop,
}

impl LowConfidenceAction {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => LowConfidenceAction::Continue,
            2 => LowConfidenceAction::Adapt,
            3 => LowConfidenceAction::Extrapolate,
            4 => LowConfidenceAction::Stop,
            _ => LowConfidenceAction::Hold,
        }
    }
}

#[derive(Clone, Copy, Debug)]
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

// ---------------------------------------------------------------------------
// Coordinate helpers
// ---------------------------------------------------------------------------

fn norm_to_px(p: [f32; 2], dim: [usize; 2]) -> [f32; 2] {
    let sx = dim[0].saturating_sub(1).max(1) as f32;
    let sy = dim[1].saturating_sub(1).max(1) as f32;
    [p[0] * sx, p[1] * sy]
}

fn px_to_norm(p: [f32; 2], dim: [usize; 2]) -> [f32; 2] {
    let sx = dim[0].saturating_sub(1).max(1) as f32;
    let sy = dim[1].saturating_sub(1).max(1) as f32;
    [p[0] / sx, p[1] / sy]
}

// ---------------------------------------------------------------------------
// Patches and scores
// ---------------------------------------------------------------------------

/// A flattened, unpremultiplied RGB patch. The fourth slot of each sample is
/// the weight: 1 for usable samples and 0 where alpha was negligible.
#[derive(Clone, Debug)]
struct Patch {
    samples: Vec<[f32; 4]>,
    valid: usize,
}

impl Patch {
    fn empty() -> Self {
        Patch {
            samples: Vec::new(),
            valid: 0,
        }
    }

    /// Fill a reusable buffer. A 300-point frame evaluates hundreds of
    /// thousands of candidate patches; allocating a fresh Vec for each one
    /// dominated the matcher once the search itself was parallelised.
    fn extract_into(&mut self, img: &Image, centre: [f32; 2], radius: [usize; 2]) {
        let rx = radius[0].max(1);
        let ry = radius[1].max(1);
        let width = rx.saturating_mul(2).saturating_add(1);
        let height = ry.saturating_mul(2).saturating_add(1);
        if self.samples.len() != width * height {
            self.samples.resize(width * height, [0.0; 4]);
        }
        let mut valid = 0usize;
        let xmax = img.w.saturating_sub(1) as f32;
        let ymax = img.h.saturating_sub(1) as f32;
        for y in 0..height {
            let sy = (centre[1] + y as f32 - ry as f32).clamp(0.0, ymax);
            for x in 0..width {
                let sx = (centre[0] + x as f32 - rx as f32).clamp(0.0, xmax);
                let p = img.sample(sx, sy, false);
                let a = p[3];
                if a.is_finite() && a > 1e-4 {
                    let inv = 1.0 / a;
                    self.samples[y * width + x] = [p[0] * inv, p[1] * inv, p[2] * inv, 1.0];
                    valid += 1;
                } else {
                    self.samples[y * width + x] = [0.0, 0.0, 0.0, 0.0];
                }
            }
        }
        self.valid = valid;
    }

    fn extract(img: &Image, centre: [f32; 2], radius: [usize; 2]) -> Self {
        let mut patch = Patch::empty();
        patch.extract_into(img, centre, radius);
        patch
    }
}

fn score_patch(candidate: &Patch, template: &Patch, mode: usize) -> f32 {
    if candidate.samples.len() != template.samples.len() {
        return 0.0;
    }
    let n = template.valid.min(candidate.valid);
    if n == 0 {
        return 0.0;
    }
    match mode {
        0 => {
            let mut acc = 0.0f64;
            for (a, b) in candidate.samples.iter().zip(&template.samples) {
                let w = a[3] as f64 * b[3] as f64;
                if w <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    let d = a[c] as f64 - b[c] as f64;
                    acc += w * d * d;
                }
            }
            (1.0 - acc / (n as f64 * 3.0)).clamp(0.0, 1.0) as f32
        }
        1 => {
            let mut acc = 0.0f64;
            for (a, b) in candidate.samples.iter().zip(&template.samples) {
                let w = a[3] as f64 * b[3] as f64;
                if w <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    acc += w * ((a[c] as f64 - b[c] as f64).abs());
                }
            }
            (1.0 - acc / (n as f64 * 3.0)).clamp(0.0, 1.0) as f32
        }
        2 | 3 => {
            let centered = mode == 3;
            let mut mean_a = [0.0f64; 3];
            let mut mean_b = [0.0f64; 3];
            if centered {
                let mut sum_a = 0.0f64;
                let mut sum_b = 0.0f64;
                for s in &template.samples {
                    let w = s[3] as f64;
                    if w <= 0.0 {
                        continue;
                    }
                    sum_a += w;
                    for c in 0..3 {
                        mean_a[c] += w * s[c] as f64;
                    }
                }
                for s in &candidate.samples {
                    let w = s[3] as f64;
                    if w <= 0.0 {
                        continue;
                    }
                    sum_b += w;
                    for c in 0..3 {
                        mean_b[c] += w * s[c] as f64;
                    }
                }
                if sum_a > 0.0 {
                    for c in 0..3 {
                        mean_a[c] /= sum_a;
                    }
                }
                if sum_b > 0.0 {
                    for c in 0..3 {
                        mean_b[c] /= sum_b;
                    }
                }
            }
            let mut dot = 0.0f64;
            let mut norm_a = 0.0f64;
            let mut norm_b = 0.0f64;
            for (a, b) in candidate.samples.iter().zip(&template.samples) {
                let w = a[3] as f64 * b[3] as f64;
                if w <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    let av = w * (b[c] as f64 - if centered { mean_a[c] } else { 0.0 });
                    let bv = w * (a[c] as f64 - if centered { mean_b[c] } else { 0.0 });
                    dot += av * bv;
                    norm_a += av * av;
                    norm_b += bv * bv;
                }
            }
            let den = (norm_a * norm_b).sqrt();
            if !den.is_finite() || den < 1e-12 {
                0.0
            } else {
                (dot / den).clamp(-1.0, 1.0) as f32
            }
        }
        _ => 0.0,
    }
}

fn apply_blur(img: &Image, sigma: f32) -> Image {
    if !sigma.is_finite() || sigma <= 0.0 {
        return img.clone();
    }
    let radius = (sigma * 2.0).ceil().max(1.0) as usize;
    let radius = radius.min(16);
    let mut weights = Vec::with_capacity(radius * 2 + 1);
    let mut total = 0.0f32;
    for d in -(radius as isize)..=(radius as isize) {
        let w = (-0.5 * (d as f32 / sigma).powi(2)).exp();
        weights.push(w);
        total += w;
    }
    if total <= 0.0 {
        return img.clone();
    }
    for w in &mut weights {
        *w /= total;
    }
    let (w, h) = (img.w, img.h);
    // Both blur passes are row-independent, so spread rows over Rayon's pool.
    // Pre-blur runs once per analysis frame and used to be a serial scan of
    // the full plate even though every other image op in the engine is
    // already parallel.
    let mut tmp = vec![[0.0f32; 4]; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, out) in row.iter_mut().enumerate() {
            let mut acc = [0.0f32; 4];
            for (k, wt) in weights.iter().enumerate() {
                let sx = (x as isize + k as isize - radius as isize).clamp(0, w as isize - 1);
                let p = img.px[y * w + sx as usize];
                for c in 0..4 {
                    acc[c] += p[c] * wt;
                }
            }
            *out = acc;
        }
    });
    let mut out = Image::new(w, h);
    out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, out) in row.iter_mut().enumerate() {
            let mut acc = [0.0f32; 4];
            for (k, wt) in weights.iter().enumerate() {
                let sy = (y as isize + k as isize - radius as isize).clamp(0, h as isize - 1);
                let p = tmp[sy as usize * w + x];
                for c in 0..4 {
                    acc[c] += p[c] * wt;
                }
            }
            *out = acc;
        }
    });
    out
}

struct Pyramid {
    levels: Vec<Image>,
}

impl Pyramid {
    fn build(img: &Image, max_levels: usize) -> Self {
        let mut levels = vec![img.clone()];
        for _ in 1..max_levels.max(1) {
            let prev = levels.last().unwrap();
            let w = (prev.w / 2).max(1);
            let h = (prev.h / 2).max(1);
            if w == prev.w && h == prev.h {
                break;
            }
            levels.push(prev.resized(w, h));
        }
        Pyramid { levels }
    }
}

fn level_radius(radius: [usize; 2], level: usize) -> [usize; 2] {
    [
        (radius[0] >> level).max(1),
        (radius[1] >> level).max(1),
    ]
}

fn pyramid_levels(radius: [usize; 2]) -> usize {
    let m = radius[0].min(radius[1]).max(1);
    if m >= 16 {
        3
    } else if m >= 8 {
        2
    } else {
        1
    }
}

fn extract_templates_from_image(
    img: &Image,
    points: &[[f32; 2]],
    radius: [usize; 2],
    levels: usize,
) -> Vec<Vec<Patch>> {
    let pyramid = Pyramid::build(img, levels);
    points
        .iter()
        .map(|p| {
            pyramid
                .levels
                .iter()
                .enumerate()
                .map(|(level, image)| {
                    let centre = norm_to_px(*p, [image.w, image.h]);
                    Patch::extract(image, centre, level_radius(radius, level))
                })
                .collect()
        })
        .collect()
}

fn extract_templates(
    img: &Image,
    points: &[[f32; 2]],
    radius: [usize; 2],
    blur: f32,
    levels: usize,
) -> Vec<Vec<Patch>> {
    let blurred = apply_blur(img, blur);
    extract_templates_from_image(&blurred, points, radius, levels)
}

/// Confirm that a candidate patch in `current` really came from the tracked
/// position in `previous`. A single correlation peak can land on repeated
/// architecture or water texture and then drag the track away; a second,
/// backwards match has to return to the previous position.
fn verify_candidate(
    current: &Image,
    previous: &Image,
    candidate_px: [f32; 2],
    old_px: [f32; 2],
    radius: [usize; 2],
    mode: usize,
    min_score: f32,
    scratch: &mut Patch,
) -> Option<f32> {
    if current.w != previous.w || current.h != previous.h {
        return None;
    }
    let candidate = Patch::extract(current, candidate_px, radius);
    let base = radius[0].max(radius[1]);
    let half = [
        (base * 2 + 6).clamp(4, 18),
        (base * 2 + 6).clamp(4, 18),
    ];
    let (score, pos) = search_level_best(&candidate, previous, old_px, half, radius, mode, scratch)?;
    let dx = pos[0] as f32 - old_px[0];
    let dy = pos[1] as f32 - old_px[1];
    let tolerance = base as f32 * 0.75 + 2.0;
    if score >= min_score * 0.5 && (dx * dx + dy * dy).sqrt() <= tolerance {
        Some(score)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

fn score_at(
    template: &Patch,
    image: &Image,
    pos: [i32; 2],
    radius: [usize; 2],
    mode: usize,
    scratch: &mut Patch,
) -> f32 {
    scratch.extract_into(image, [pos[0] as f32, pos[1] as f32], radius);
    score_patch(scratch, template, mode)
}

fn search_candidates(
    template: &Patch,
    image: &Image,
    centre: [i32; 2],
    half: [usize; 2],
    radius: [usize; 2],
    mode: usize,
    out: &mut Vec<(f32, i32, i32)>,
    scratch: &mut Patch,
) {
    out.clear();
    let hx = half[0] as i32;
    let hy = half[1] as i32;
    out.reserve(((2 * hx + 1).max(0) as usize).saturating_mul((2 * hy + 1).max(0) as usize));
    for dy in -hy..=hy {
        for dx in -hx..=hx {
            let pos = [centre[0] + dx, centre[1] + dy];
            let score = score_at(template, image, pos, radius, mode, scratch);
            out.push((score, pos[0], pos[1]));
        }
    }
}

fn best_two(candidates: &[(f32, i32, i32)], separation: f64) -> (f32, [i32; 2], f32, bool) {
    let mut best = (f32::NEG_INFINITY, 0i32, 0i32);
    for &(s, x, y) in candidates {
        if s > best.0 {
            best = (s, x, y);
        }
    }
    let mut second = f32::NEG_INFINITY;
    let mut found = false;
    for &(s, x, y) in candidates {
        let dx = (x - best.1) as f64;
        let dy = (y - best.2) as f64;
        if (dx * dx + dy * dy).sqrt() + 1e-9 >= separation && s > second {
            second = s;
            found = true;
        }
    }
    (
        best.0,
        [best.1, best.2],
        if found { second } else { 0.0 },
        found,
    )
}

fn refine_peak(
    template: &Patch,
    image: &Image,
    pos: [i32; 2],
    radius: [usize; 2],
    mode: usize,
    scratch: &mut Patch,
) -> [f32; 2] {
    let mut out = [pos[0] as f32, pos[1] as f32];
    for axis in 0..2 {
        let mut minus = pos;
        minus[axis] -= 1;
        let mut plus = pos;
        plus[axis] += 1;
        let sm = score_at(template, image, minus, radius, mode, scratch);
        let sc = score_at(template, image, pos, radius, mode, scratch);
        let sp = score_at(template, image, plus, radius, mode, scratch);
        let denom = sm - 2.0 * sc + sp;
        if denom.abs() > 1e-6 {
            let mut delta = 0.5 * (sm - sp) / denom;
            if !delta.is_finite() {
                delta = 0.0;
            }
            out[axis] += delta.clamp(-0.5, 0.5);
        }
    }
    out
}

/// Stateful matcher for a fixed set of patterns.
pub struct PatternTracker {
    positions: Vec<[f32; 2]>,
    velocities: Vec<[f32; 2]>,
    templates: Vec<Vec<Patch>>,
    live_templates: Vec<Vec<Patch>>,
    radius: [usize; 2],
    levels: usize,
}

impl PatternTracker {
    pub fn new(reference: &Image, points: &[[f32; 2]], opts: PatternOptions) -> Self {
        let radius = [opts.pattern_radius[0].max(1), opts.pattern_radius[1].max(1)];
        let levels = pyramid_levels(radius);
        let templates = extract_templates(reference, points, radius, opts.blur, levels);
        let positions: Vec<[f32; 2]> = points.iter().map(|p| clamp_track_position(*p)).collect();
        let count = positions.len();
        PatternTracker {
            positions,
            velocities: vec![[0.0; 2]; count],
            live_templates: templates.clone(),
            templates,
            radius,
            levels,
        }
    }

    pub fn set_positions(&mut self, positions: &[[f32; 2]], velocities: Option<&[[f32; 2]]>) {
        self.positions = positions
            .iter()
            .map(|p| clamp_track_position(*p))
            .collect();
        if let Some(v) = velocities {
            self.velocities = v.to_vec();
        } else {
            self.velocities = vec![[0.0; 2]; self.positions.len()];
        }
    }

    pub fn step(&mut self, previous: &Image, current: &Image, opts: PatternOptions) -> Vec<Match> {
        // Templates are extracted from a blurred reference. The search frames
        // must use the same blur, otherwise a 0.9 px pre-blur silently lowers
        // every score and the tracker holds for long runs of frames.
        let blurred_current = apply_blur(current, opts.blur);
        let blurred_previous = apply_blur(previous, opts.blur);
        let pyramid = Pyramid::build(&blurred_current, self.levels);

        if opts.ref_mode == 1 && previous.w == current.w && previous.h == current.h {
            self.live_templates = extract_templates_from_image(
                &blurred_previous,
                &self.positions,
                self.radius,
                self.levels,
            );
        }

        // Every tracker owns its templates, prediction and acceptance test.
        // With 200-300 points the correlation search dominates the whole
        // analysis, so run the independent points on the shared Rayon pool.
        // Collecting into a Vec preserves the authored point order exactly.
        let matches: Vec<(Match, [f32; 2])> = (0..self.positions.len())
            .into_par_iter()
            .map(|i| {
                self.match_one(
                    i,
                    &blurred_current,
                    &blurred_previous,
                    &pyramid,
                    opts,
                )
            })
            .collect();
        let mut results = Vec::with_capacity(matches.len());
        for (i, (matched, velocity)) in matches.into_iter().enumerate() {
            self.positions[i] = matched.pos;
            self.velocities[i] = velocity;
            results.push(matched);
        }
        results
    }

    fn match_one(
        &self,
        i: usize,
        current: &Image,
        previous: &Image,
        pyramid: &Pyramid,
        opts: PatternOptions,
    ) -> (Match, [f32; 2]) {
        let dim = [current.w, current.h];
        let predict = opts.predict.clamp(0.0, 1.0);
        let mode = if opts.score <= 3 { opts.score } else { 0 };
        let levels: Vec<Patch> = if opts.ref_mode == 1 {
            self.live_templates
                .get(i)
                .cloned()
                .unwrap_or_else(|| self.templates[i].clone())
        } else {
            self.templates[i].clone()
        };

        let old = self.positions[i];
        let old_px = norm_to_px(old, dim);
        let velocity = self.velocities[i];
        // Reuse both the candidate list and the patch buffer across every
        // search of this point. Thousands of allocations per frame used to
        // cost more than the correlation itself.
        let mut scratch = Patch::empty();
        let mut candidates = Vec::new();
        let predicted_px = [
            old_px[0] + predict * velocity[0],
            old_px[1] + predict * velocity[1],
        ];

        // Coarse levels narrow the centre; the final decision is always
        // made at full resolution. Once a coarse pass succeeded, the
        // full-resolution window only has to cover its quantisation error,
        // not the entire user search area again.
        let mut centre = predicted_px;
        let mut coarse_ok = false;
        for level in (1..self.levels).rev() {
            if let Some(template) = levels.get(level) {
                let image = &pyramid.levels[level];
                let scale = (1usize << level) as f32;
                let half = [
                    (opts.search_half[0] >> level).max(1),
                    (opts.search_half[1] >> level).max(1),
                ];
                let coarse_centre = [centre[0] / scale, centre[1] / scale];
                if let Some((_, pos)) = search_level_best(
                    template,
                    image,
                    coarse_centre,
                    half,
                    level_radius(self.radius, level),
                    mode,
                    &mut scratch,
                ) {
                    centre = [pos[0] as f32 * scale, pos[1] as f32 * scale];
                    coarse_ok = true;
                }
            }
        }
        let narrow_half = if coarse_ok {
            [
                (opts.search_half[0] / 4).clamp(2, opts.search_half[0].max(2)),
                (opts.search_half[1] / 4).clamp(2, opts.search_half[1].max(2)),
            ]
        } else {
            opts.search_half
        };

        let image = &pyramid.levels[0];
        let template = &levels[0];
        let search_centre = [centre[0].round() as i32, centre[1].round() as i32];
        search_candidates(
            template,
            image,
            search_centre,
            narrow_half,
            self.radius,
            mode,
            &mut candidates,
            &mut scratch,
        );
        let (mut score, mut best_pos, mut second, mut has_second) =
            best_two(&candidates, 2.0);

        if score < opts.min_score || (has_second && score - second < opts.min_margin) {
            let wide = [
                opts.search_half[0].saturating_mul(4),
                opts.search_half[1].saturating_mul(4),
            ];
            // A full-resolution ±4× search costs tens of millions of
            // samples per track. Run the wide pass on the coarse level,
            // then confirm with a medium full-resolution window. With no
            // coarse level the original wide search is still required.
            let mut retry_centre = predicted_px;
            let mut retry_half = wide;
            if self.levels > 1 {
                if let Some(coarse_template) = levels.get(1) {
                    let scale = 2.0f32;
                    let half = [
                        (wide[0] >> 1).max(1),
                        (wide[1] >> 1).max(1),
                    ];
                    if let Some((_, pos)) = search_level_best(
                        coarse_template,
                        &pyramid.levels[1],
                        [predicted_px[0] / scale, predicted_px[1] / scale],
                        half,
                        level_radius(self.radius, 1),
                        mode,
                        &mut scratch,
                    ) {
                        retry_centre = [pos[0] as f32 * scale, pos[1] as f32 * scale];
                    }
                }
                retry_half = [
                    (opts.search_half[0] / 2).clamp(4, opts.search_half[0].max(4)),
                    (opts.search_half[1] / 2).clamp(4, opts.search_half[1].max(4)),
                ];
            }
            search_candidates(
                template,
                image,
                [retry_centre[0].round() as i32, retry_centre[1].round() as i32],
                retry_half,
                self.radius,
                mode,
                &mut candidates,
                &mut scratch,
            );
            let (s2, p2, sec2, has2) = best_two(&candidates, 2.0);
            score = s2;
            best_pos = p2;
            second = sec2;
            has_second = has2;
        }

        let mut refined =
            refine_peak(template, image, best_pos, self.radius, mode, &mut scratch);
        let best_verified = verify_candidate(
            current,
            previous,
            refined,
            old_px,
            self.radius,
            mode,
            opts.min_score,
            &mut scratch,
        )
        .is_some();
        let peak_dx = refined[0] - predicted_px[0];
        let peak_dy = refined[1] - predicted_px[1];
        let motion_slack = self.radius[0].min(self.radius[1]) as f32 * 0.75 + 3.0;
        let motion_ok = (peak_dx * peak_dx + peak_dy * peak_dy).sqrt() <= motion_slack;
        // A backwards-verified peak close to the prediction is trustworthy
        // even when a clipped or repeated patch leaves a second similar
        // score. The uniqueness margin still matters for unverified drift.
        let margin_ok = score >= opts.min_score
            && (!has_second
                || score - second >= opts.min_margin
                || (best_verified && motion_ok));
        let mut accepted = margin_ok && best_verified;

        // A high single-frame correlation is not enough: repeated windows and
        // moving texture can produce a convincing decoy at the search edge.
        // If the best peak fails the backwards check, try the next verified
        // peaks before falling back to the low-confidence action. An ambiguous
        // tie between equally good peaks is a reason to hold, not to choose
        // whichever window happens to sort next.
        if !accepted && !best_verified {
            let mut ranked: Vec<&(f32, i32, i32)> = candidates.iter().collect();
            ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
            for &(candidate_score, x, y) in ranked.into_iter().take(24) {
                if candidate_score < opts.min_score {
                    break;
                }
                let dx = x - best_pos[0];
                let dy = y - best_pos[1];
                if (dx * dx + dy * dy) <= 4 {
                    continue;
                }
                let candidate_refined =
                    refine_peak(template, image, [x, y], self.radius, mode, &mut scratch);
                if verify_candidate(
                    current,
                    previous,
                    candidate_refined,
                    old_px,
                    self.radius,
                    mode,
                    opts.min_score,
                    &mut scratch,
                )
                .is_some()
                {
                    score = candidate_score;
                    refined = candidate_refined;
                    accepted = true;
                    break;
                }
            }
        }

        let mut position = clamp_track_position(px_to_norm(refined, dim));
        let mut velocity_out = velocity;
        let mut held = false;
        let mut stop = false;

        if accepted {
            let now = norm_to_px(position, dim);
            velocity_out = [now[0] - old_px[0], now[1] - old_px[1]];
        } else {
            match LowConfidenceAction::from_index(opts.action) {
                LowConfidenceAction::Hold => {
                    position = old;
                    held = true;
                }
                LowConfidenceAction::Continue => {
                    position = clamp_track_position(px_to_norm(predicted_px, dim));
                }
                LowConfidenceAction::Adapt => {
                    let plausible = score > 0.0 && score >= opts.min_score * 0.5;
                    if plausible {
                        let now = norm_to_px(position, dim);
                        velocity_out = [now[0] - old_px[0], now[1] - old_px[1]];
                    } else {
                        position = old;
                        held = true;
                    }
                }
                LowConfidenceAction::Extrapolate => {
                    let advance = [old_px[0] + velocity[0], old_px[1] + velocity[1]];
                    position = clamp_track_position(px_to_norm(advance, dim));
                    held = true;
                }
                LowConfidenceAction::Stop => {
                    position = old;
                    held = true;
                    stop = true;
                }
            }
        }

        (
            Match {
                pos: position,
                score,
                stop,
                held,
            },
            velocity_out,
        )
    }
}

fn search_level_best(
    template: &Patch,
    image: &Image,
    centre: [f32; 2],
    half: [usize; 2],
    radius: [usize; 2],
    mode: usize,
    scratch: &mut Patch,
) -> Option<(f32, [i32; 2])> {
    let c = [centre[0].round() as i32, centre[1].round() as i32];
    let mut best: Option<(f32, i32, i32)> = None;
    for dy in -(half[1] as i32)..=(half[1] as i32) {
        for dx in -(half[0] as i32)..=(half[0] as i32) {
            let pos = [c[0] + dx, c[1] + dy];
            let score = score_at(template, image, pos, radius, mode, scratch);
            if best.map_or(true, |(current, _, _)| score > current) {
                best = Some((score, pos[0], pos[1]));
            }
        }
    }
    best.map(|(s, x, y)| (s, [x, y]))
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
) -> Vec<Match> {
    let mut tracker = PatternTracker::new(reference, reference_points, opts);
    tracker.set_positions(last_points, Some(velocities));
    let matches = tracker.step(previous, current, opts);
    *velocities = tracker.velocities.clone();
    matches
}

// ---------------------------------------------------------------------------
// Planar grids and homographies
// ---------------------------------------------------------------------------

pub fn planar_grid(quad: &[[f32; 2]; 4], count: usize) -> Vec<[f32; 2]> {
    let count = count.max(1);
    let mut out = Vec::with_capacity(count.saturating_mul(count));
    for row in 0..count {
        let v = if count == 1 {
            0.0
        } else {
            row as f32 / (count - 1) as f32
        };
        for col in 0..count {
            let u = if count == 1 {
                0.0
            } else {
                col as f32 / (count - 1) as f32
            };
            let top = [
                quad[0][0] + (quad[1][0] - quad[0][0]) * u,
                quad[0][1] + (quad[1][1] - quad[0][1]) * u,
            ];
            let bottom = [
                quad[3][0] + (quad[2][0] - quad[3][0]) * u,
                quad[3][1] + (quad[2][1] - quad[3][1]) * u,
            ];
            out.push([
                top[0] + (bottom[0] - top[0]) * v,
                top[1] + (bottom[1] - top[1]) * v,
            ]);
        }
    }
    out
}

fn is_finite_matrix(m: [[f64; 3]; 3]) -> bool {
    m.iter().all(|row| row.iter().all(|v| v.is_finite()))
}

fn mat_mul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0f64; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            for k in 0..3 {
                out[r][c] += a[r][k] * b[k][c];
            }
        }
    }
    out
}

fn solve_linear(mut a: Vec<Vec<f64>>, n: usize) -> Option<Vec<f64>> {
    for col in 0..n {
        let mut pivot = col;
        for row in col + 1..n {
            if a[row][col].abs() > a[pivot][col].abs() {
                pivot = row;
            }
        }
        if !a[pivot][col].is_finite() || a[pivot][col].abs() < 1e-12 {
            return None;
        }
        if pivot != col {
            a.swap(col, pivot);
        }
        let inv = 1.0 / a[col][col];
        for c in col..=n {
            a[col][c] *= inv;
        }
        for row in 0..n {
            if row == col {
                continue;
            }
            let factor = a[row][col];
            if !factor.is_finite() || factor.abs() < 1e-18 {
                continue;
            }
            for c in col..=n {
                a[row][c] -= factor * a[col][c];
            }
        }
    }
    let solution: Vec<f64> = (0..n).map(|i| a[i][n]).collect();
    if solution.iter().all(|v| v.is_finite()) {
        Some(solution)
    } else {
        None
    }
}

fn solve_normal_equations(rows: &[Vec<f64>], n: usize) -> Option<Vec<f64>> {
    let mut ata = vec![vec![0.0f64; n + 1]; n];
    for row in rows {
        for i in 0..n {
            for j in 0..n {
                ata[i][j] += row[i] * row[j];
            }
            ata[i][n] += row[i] * row[n];
        }
    }
    solve_linear(ata, n)
}

fn normalise_points(points: &[[f32; 2]]) -> ([f64; 2], f64) {
    let n = points.len().max(1) as f64;
    let mut cx = 0.0f64;
    let mut cy = 0.0f64;
    for p in points {
        cx += p[0] as f64;
        cy += p[1] as f64;
    }
    cx /= n;
    cy /= n;
    let mut mean = 0.0f64;
    for p in points {
        mean += ((p[0] as f64 - cx).powi(2) + (p[1] as f64 - cy).powi(2)).sqrt();
    }
    mean /= n;
    let scale = if mean > 1e-12 { 2.0f64.sqrt() / mean } else { 1.0 };
    ([cx, cy], scale)
}

fn solve_dlt(rows: &[[f64; 9]]) -> Option<[[f64; 3]; 3]> {
    let mut ata = vec![vec![0.0f64; 9]; 8];
    for row in rows {
        for i in 0..8 {
            for j in 0..8 {
                ata[i][j] += row[i] * row[j];
            }
            ata[i][8] += row[i] * row[8];
        }
    }
    let x = solve_linear(ata, 8)?;
    let h = [
        [x[0], x[1], x[2]],
        [x[3], x[4], x[5]],
        [x[6], x[7], 1.0],
    ];
    if is_finite_matrix(h) {
        Some(h)
    } else {
        None
    }
}

/// Solve a projective map from four or more point pairs.
pub fn homography(src: &[[f32; 2]], dst: &[[f32; 2]]) -> Option<[[f64; 3]; 3]> {
    let n = src.len().min(dst.len());
    if n < 4 {
        return None;
    }
    let (sc, ss) = normalise_points(&src[..n]);
    let (dc, ds) = normalise_points(&dst[..n]);
    let mut rows = Vec::with_capacity(n * 2);
    for i in 0..n {
        let x = (src[i][0] as f64 - sc[0]) * ss;
        let y = (src[i][1] as f64 - sc[1]) * ss;
        let u = (dst[i][0] as f64 - dc[0]) * ds;
        let v = (dst[i][1] as f64 - dc[1]) * ds;
        rows.push([x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u]);
        rows.push([0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v]);
    }
    let normalised = solve_dlt(&rows)?;
    let forward = [
        [ss, 0.0, -ss * sc[0]],
        [0.0, ss, -ss * sc[1]],
        [0.0, 0.0, 1.0],
    ];
    let backward = [
        [1.0 / ds, 0.0, dc[0]],
        [0.0, 1.0 / ds, dc[1]],
        [0.0, 0.0, 1.0],
    ];
    let h = mat_mul(&mat_mul(&backward, &normalised), &forward);
    if is_finite_matrix(h) {
        Some(h)
    } else {
        None
    }
}

pub fn apply_homography(h: &[[f64; 3]; 3], p: [f32; 2]) -> [f32; 2] {
    let x = p[0] as f64;
    let y = p[1] as f64;
    let w = h[2][0] * x + h[2][1] * y + h[2][2];
    if !w.is_finite() || w.abs() < 1e-12 {
        return [0.0, 0.0];
    }
    let nx = (h[0][0] * x + h[0][1] * y + h[0][2]) / w;
    let ny = (h[1][0] * x + h[1][1] * y + h[1][2]) / w;
    if nx.is_finite() && ny.is_finite() {
        [nx as f32, ny as f32]
    } else {
        [0.0, 0.0]
    }
}

pub fn invert_homography(h: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = h[0][0] * (h[1][1] * h[2][2] - h[1][2] * h[2][1])
        - h[0][1] * (h[1][0] * h[2][2] - h[1][2] * h[2][0])
        + h[0][2] * (h[1][0] * h[2][1] - h[1][1] * h[2][0]);
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let out = [
        [
            (h[1][1] * h[2][2] - h[1][2] * h[2][1]) * inv,
            (h[0][2] * h[2][1] - h[0][1] * h[2][2]) * inv,
            (h[0][1] * h[1][2] - h[0][2] * h[1][1]) * inv,
        ],
        [
            (h[1][2] * h[2][0] - h[1][0] * h[2][2]) * inv,
            (h[0][0] * h[2][2] - h[0][2] * h[2][0]) * inv,
            (h[0][2] * h[1][0] - h[0][0] * h[1][2]) * inv,
        ],
        [
            (h[1][0] * h[2][1] - h[1][1] * h[2][0]) * inv,
            (h[0][1] * h[2][0] - h[0][0] * h[2][1]) * inv,
            (h[0][0] * h[1][1] - h[0][1] * h[1][0]) * inv,
        ],
    ];
    if is_finite_matrix(out) {
        Some(out)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Transform fitting
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct TrackModel {
    pub matrix: [[f64; 3]; 3],
    pub inliers: usize,
    pub total: usize,
}

impl TrackModel {
    pub fn apply(&self, p: [f32; 2]) -> [f32; 2] {
        apply_homography(&self.matrix, p)
    }
}

fn min_required(model: usize) -> usize {
    match model {
        0 => 1,
        4 => 3,
        5 => 4,
        _ => 2,
    }
}

/// Reduce a requested model until the supplied point count can support it.
pub fn effective_model(model: usize, count: usize) -> usize {
    let mut m = model.min(5);
    while m > 0 && min_required(m) > count {
        m -= 1;
    }
    m
}

fn normalise_h(mut h: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    if !is_finite_matrix(h) {
        return None;
    }
    let k = h[2][2];
    if k.abs() > 1e-9 {
        for row in &mut h {
            for value in row {
                *value /= k;
            }
        }
    }
    Some(h)
}

fn fit_on_subset(
    model: usize,
    src: &[[f32; 2]],
    dst: &[[f32; 2]],
    idx: &[usize],
) -> Option<[[f64; 3]; 3]> {
    if idx.is_empty() {
        return None;
    }
    let mut sx = 0.0f64;
    let mut sy = 0.0f64;
    let mut dx = 0.0f64;
    let mut dy = 0.0f64;
    for &i in idx {
        sx += src[i][0] as f64;
        sy += src[i][1] as f64;
        dx += dst[i][0] as f64;
        dy += dst[i][1] as f64;
    }
    let count = idx.len() as f64;
    let scx = sx / count;
    let scy = sy / count;
    let dcx = dx / count;
    let dcy = dy / count;

    match model {
        0 => Some([
            [1.0, 0.0, dcx - scx],
            [0.0, 1.0, dcy - scy],
            [0.0, 0.0, 1.0],
        ]),
        1 | 3 => {
            if idx.len() < 2 {
                return None;
            }
            let mut re = 0.0f64;
            let mut im = 0.0f64;
            let mut denom = 0.0f64;
            for &i in idx {
                let xr = src[i][0] as f64 - scx;
                let yr = src[i][1] as f64 - scy;
                let xd = dst[i][0] as f64 - dcx;
                let yd = dst[i][1] as f64 - dcy;
                re += xr * xd + yr * yd;
                im += xr * yd - yr * xd;
                denom += xr * xr + yr * yr;
            }
            if denom < 1e-12 {
                return None;
            }
            let mut a = re / denom;
            let mut b = im / denom;
            if model == 1 {
                let mag = (a * a + b * b).sqrt();
                if mag < 1e-12 {
                    return None;
                }
                a /= mag;
                b /= mag;
            }
            let tx = dcx - (a * scx - b * scy);
            let ty = dcy - (b * scx + a * scy);
            Some([[a, -b, tx], [b, a, ty], [0.0, 0.0, 1.0]])
        }
        2 => {
            if idx.len() < 2 {
                return None;
            }
            let mut num = 0.0f64;
            let mut denom = 0.0f64;
            for &i in idx {
                let xr = src[i][0] as f64 - scx;
                let yr = src[i][1] as f64 - scy;
                let xd = dst[i][0] as f64 - dcx;
                let yd = dst[i][1] as f64 - dcy;
                num += xr * xd + yr * yd;
                denom += xr * xr + yr * yr;
            }
            if denom < 1e-12 {
                return None;
            }
            let scale = num / denom;
            Some([
                [scale, 0.0, dcx - scale * scx],
                [0.0, scale, dcy - scale * scy],
                [0.0, 0.0, 1.0],
            ])
        }
        4 => {
            if idx.len() < 3 {
                return None;
            }
            let mut rows = Vec::with_capacity(idx.len() * 2);
            for &i in idx {
                let x = src[i][0] as f64;
                let y = src[i][1] as f64;
                let u = dst[i][0] as f64;
                let v = dst[i][1] as f64;
                rows.push(vec![x, y, 1.0, 0.0, 0.0, 0.0, u]);
                rows.push(vec![0.0, 0.0, 0.0, x, y, 1.0, v]);
            }
            let p = solve_normal_equations(&rows, 6)?;
            Some([
                [p[0], p[1], p[2]],
                [p[3], p[4], p[5]],
                [0.0, 0.0, 1.0],
            ])
        }
        5 => {
            let source: Vec<[f32; 2]> = idx.iter().map(|&i| src[i]).collect();
            let target: Vec<[f32; 2]> = idx.iter().map(|&i| dst[i]).collect();
            let h = homography(&source, &target)?;
            normalise_h(h)
        }
        _ => None,
    }
}

fn select_candidates(count: usize, limit: usize) -> Vec<usize> {
    if count <= limit {
        return (0..count).collect();
    }
    (0..limit).map(|i| i * count / limit).collect()
}

fn combinations(candidates: &[usize], k: usize, limit: usize) -> Vec<Vec<usize>> {
    fn recurse(
        start: usize,
        candidates: &[usize],
        k: usize,
        current: &mut Vec<usize>,
        out: &mut Vec<Vec<usize>>,
        limit: usize,
    ) {
        if out.len() >= limit {
            return;
        }
        if current.len() == k {
            out.push(current.clone());
            return;
        }
        let needed = k - current.len();
        for pos in start..candidates.len() {
            if candidates.len() - pos < needed {
                break;
            }
            current.push(candidates[pos]);
            recurse(pos + 1, candidates, k, current, out, limit);
            current.pop();
            if out.len() >= limit {
                return;
            }
        }
    }
    let mut out = Vec::new();
    let mut current = Vec::new();
    recurse(0, candidates, k, &mut current, &mut out, limit);
    out
}

fn inlier_indices(
    h: &[[f64; 3]; 3],
    src: &[[f32; 2]],
    dst: &[[f32; 2]],
    count: usize,
    tolerance: f64,
) -> Vec<usize> {
    let mut out = Vec::new();
    for i in 0..count {
        let p = apply_homography(h, src[i]);
        let dx = p[0] as f64 - dst[i][0] as f64;
        let dy = p[1] as f64 - dst[i][1] as f64;
        let residual = (dx * dx + dy * dy).sqrt();
        if residual.is_finite() && residual <= tolerance {
            out.push(i);
        }
    }
    out
}

fn residual_sum(h: &[[f64; 3]; 3], src: &[[f32; 2]], dst: &[[f32; 2]], idx: &[usize]) -> f64 {
    let mut total = 0.0f64;
    for &i in idx {
        let p = apply_homography(h, src[i]);
        let dx = p[0] as f64 - dst[i][0] as f64;
        let dy = p[1] as f64 - dst[i][1] as f64;
        total += dx * dx + dy * dy;
    }
    total
}

/// Fit a 3x3 map from reference pixels to current pixels with outlier
/// rejection, degrading the requested model when the data cannot support it.
pub fn fit_track_model(
    reference: &[[f32; 2]],
    current: &[[f32; 2]],
    dim: [usize; 2],
    model: usize,
) -> Option<TrackModel> {
    let count = reference.len().min(current.len());
    if count == 0 {
        return None;
    }
    let tolerance = ((dim[0].min(dim[1]) as f64) * 0.004).clamp(1.5, 6.0);
    let candidates = select_candidates(count, 12);
    let mut fitted = effective_model(model, count);

    loop {
        let subsets = combinations(&candidates, min_required(fitted), 512);
        let mut best: Vec<usize> = Vec::new();
        let mut best_error = f64::INFINITY;
        for subset in &subsets {
            if let Some(h) = fit_on_subset(fitted, reference, current, subset) {
                let inliers = inlier_indices(&h, reference, current, count, tolerance);
                let error = residual_sum(&h, reference, current, &inliers);
                if inliers.len() > best.len() || (inliers.len() == best.len() && error < best_error)
                {
                    best = inliers;
                    best_error = error;
                }
            }
        }
        if !best.is_empty() {
            if let Some(h) = fit_on_subset(fitted, reference, current, &best) {
                let final_inliers = inlier_indices(&h, reference, current, count, tolerance);
                return Some(TrackModel {
                    matrix: h,
                    inliers: final_inliers.len(),
                    total: count,
                });
            }
        }
        if fitted == 0 {
            return None;
        }
        fitted -= 1;
    }
}

fn normalised_quad_step_ok(
    corners: &[[f32; 2]; 4],
    previous: &[[f32; 2]; 4],
    max_step_px: f32,
    dim: [usize; 2],
) -> bool {
    let sx = dim[0].saturating_sub(1).max(1) as f32;
    let sy = dim[1].saturating_sub(1).max(1) as f32;
    for i in 0..4 {
        let c = corners[i];
        if !c[0].is_finite() || !c[1].is_finite() {
            return false;
        }
        // The file format permits [-1, 2], but a corner sitting exactly on
        // the clamp boundary is a lost solve rather than real image motion.
        if c[0] <= TRACK_COORD_MIN + 1e-3
            || c[0] >= TRACK_COORD_MAX - 1e-3
            || c[1] <= TRACK_COORD_MIN + 1e-3
            || c[1] >= TRACK_COORD_MAX - 1e-3
        {
            return false;
        }
        let dx = (c[0] - previous[i][0]) * sx;
        let dy = (c[1] - previous[i][1]) * sy;
        if (dx * dx + dy * dy).sqrt() > max_step_px {
            return false;
        }
    }
    let mut area = 0.0f64;
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        area += (a[0] as f64 * b[1] as f64) - (b[0] as f64 * a[1] as f64);
    }
    (area.abs() * sx as f64 * sy as f64) > 16.0
}

/// Warp a tracked grid onto its quad corners using only confident measurements.
///
/// Every accepted feature is treated as a suspect until a robust fit says
/// otherwise. A least-squares homography over all grid points lets a handful
/// of repeated-window matches tilt the plane by hundreds of pixels, so the
/// fit is RANSAC-backed and the resulting corners are checked against the
/// previous frame before they are written as keys.
pub fn fit_planar(
    start_grid: &[[f32; 2]],
    matches: &[Match],
    start_quad: [[f32; 2]; 4],
    previous_quad: [[f32; 2]; 4],
    dim: [usize; 2],
    search_half: [usize; 2],
    min_score: f32,
) -> [[f32; 2]; 4] {
    let sx = dim[0].saturating_sub(1).max(1) as f32;
    let sy = dim[1].saturating_sub(1).max(1) as f32;
    let mut src = Vec::new();
    let mut dst = Vec::new();
    for (i, m) in matches.iter().enumerate() {
        if i >= start_grid.len() || m.held || m.stop || !m.pos[0].is_finite() || !m.pos[1].is_finite() {
            continue;
        }
        if m.score < min_score {
            continue;
        }
        src.push([start_grid[i][0] * sx, start_grid[i][1] * sy]);
        dst.push([
            clamp_track_position(m.pos)[0] * sx,
            clamp_track_position(m.pos)[1] * sy,
        ]);
    }

    let search_px = ((search_half[0] as f32).powi(2) + (search_half[1] as f32).powi(2)).sqrt();
    let max_step_px = (search_px * 1.75 + 8.0).min(dim[0].min(dim[1]) as f32 * 0.2);

    // Projective first, then degrade to similarity and translation if the
    // projective solution is unstable. Holding the previous quad is always
    // preferable to writing a runaway corner as a real key.
    for model in [5usize, 3, 0] {
        if src.len() < min_required(model) {
            continue;
        }
        if let Some(model_fit) = fit_track_model(&src, &dst, dim, model) {
            let quad_px = start_quad.map(|p| [p[0] * sx, p[1] * sy]);
            let corners = quad_px
                .map(|p| apply_homography(&model_fit.matrix, p))
                .map(|p| clamp_track_position([p[0] / sx, p[1] / sy]));
            if normalised_quad_step_ok(&corners, &previous_quad, max_step_px, dim) {
                return corners;
            }
        }
    }
    previous_quad
}

// ---------------------------------------------------------------------------
// Automatic feature seeding and track relevance
// ---------------------------------------------------------------------------

/// One automatically detected feature candidate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feature {
    /// Normalised position, using the same convention as track points.
    pub pos: [f32; 2],
    /// Response relative to the strongest candidate in the frame, in `[0, 1]`.
    pub strength: f32,
}

/// Detect distinctive, spatially separated features on one frame.
///
/// The detector uses the smaller eigenvalue of the local structure tensor,
/// which responds to corners and textured intersections while suppressing
/// flat regions and single edges. It is deterministic: identical images always
/// produce identical candidates in descending response order.
pub fn detect_features(
    img: &Image,
    count: usize,
    min_separation_px: f32,
    pattern_radius: [usize; 2],
) -> Vec<Feature> {
    if count == 0 || img.w < 3 || img.h < 3 {
        return Vec::new();
    }
    let (w, h) = (img.w, img.h);
    // Feature detection scans every pixel of the plate several times. At 4K
    // that is tens of millions of samples before the first tracker is even
    // seeded, so each scan is split into independent rows on the Rayon pool.
    let mut luma = vec![0.0f32; w * h];
    let mut valid = vec![false; w * h];
    luma.par_iter_mut()
        .zip(valid.par_iter_mut())
        .zip(img.px.par_iter())
        .for_each(|((y_out, valid_out), p)| {
            let a = p[3];
            if !a.is_finite() || a <= 1e-3 {
                return;
            }
            let inv = 1.0 / a;
            let y = 0.2126 * p[0] * inv + 0.7152 * p[1] * inv + 0.0722 * p[2] * inv;
            if y.is_finite() {
                *y_out = y.clamp(0.0, 1.0);
                *valid_out = true;
            }
        });

    let mut gx_map = vec![0.0f32; w * h];
    let mut gy_map = vec![0.0f32; w * h];
    gx_map
        .par_chunks_mut(w)
        .zip(gy_map.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, (gx_row, gy_row))| {
            for x in 0..w {
                let i = y * w + x;
                if !valid[i] {
                    continue;
                }
                gx_row[x] = luma[y * w + (x + 1).min(w - 1)] - luma[y * w + x.saturating_sub(1)];
                gy_row[x] = luma[((y + 1).min(h - 1)) * w + x] - luma[y.saturating_sub(1) * w + x];
            }
        });

    let radius = pattern_radius[0].max(pattern_radius[1]).clamp(1, 16) as isize;
    let area = ((radius * 2 + 1) * (radius * 2 + 1)) as f32;
    let rows_end = (h as isize - radius).max(radius);
    let mut candidates: Vec<(f32, isize, isize)> = (radius..rows_end)
        .into_par_iter()
        .flat_map(|y| {
            let mut row_hits: Vec<(f32, isize, isize)> = Vec::new();
            for x in radius..(w as isize - radius) {
                let row = y as usize * w;
                let col = x as usize;
                if !valid[row + col] {
                    continue;
                }
                let mut xx = 0.0f32;
                let mut xy = 0.0f32;
                let mut yy = 0.0f32;
                for dy in -radius..=radius {
                    let sy = (y + dy) as usize;
                    for dx in -radius..=radius {
                        let sx = (x + dx) as usize;
                        let i = sy * w + sx;
                        if !valid[i] {
                            continue;
                        }
                        let gx = gx_map[i];
                        let gy = gy_map[i];
                        xx += gx * gx;
                        xy += gx * gy;
                        yy += gy * gy;
                    }
                }
                let trace = xx + yy;
                if !trace.is_finite() || trace <= 1e-6 {
                    continue;
                }
                let diff = (xx - yy).powi(2) + 4.0 * xy * xy;
                let small = (trace - diff.sqrt()).max(0.0) * 0.5 / area;
                if small.is_finite() && small > 1e-6 {
                    row_hits.push((small, x, y));
                }
            }
            row_hits
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    candidates.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
    });
    let strongest = candidates[0].0;
    let separation = min_separation_px.max(1.0);
    let mut kept: Vec<(f32, isize, isize)> = Vec::with_capacity(count.min(candidates.len()));
    // A linear separation test against every kept point turns a 300-tracker
    // seed on a 4K plate into hundreds of millions of comparisons. Bucket the
    // kept points by separation-sized cells and inspect only the 3x3
    // neighbourhood; the result is identical but stays cheap at high counts.
    let cell_size = separation.ceil() as isize;
    let mut buckets: HashMap<(isize, isize), Vec<usize>> = HashMap::new();
    let occupied = |kept: &[(f32, isize, isize)],
                    buckets: &HashMap<(isize, isize), Vec<usize>>,
                    candidate: &(f32, isize, isize)|
     -> bool {
        let bx = candidate.1 / cell_size;
        let by = candidate.2 / cell_size;
        for dx in -1..=1 {
            for dy in -1..=1 {
                let Some(indices) = buckets.get(&(bx + dx, by + dy)) else {
                    continue;
                };
                for &i in indices {
                    let (_, x, y) = kept[i];
                    let ddx = candidate.1 - x;
                    let ddy = candidate.2 - y;
                    if ((ddx * ddx + ddy * ddy) as f32) < separation * separation {
                        return true;
                    }
                }
            }
        }
        false
    };

    // A plain global response ranking parks every tracker in the strongest
    // textured band. Reserve one candidate per spatial cell first, then spend
    // the remaining slots on the strongest leftovers. Columns follow the
    // frame aspect so cells stay roughly square on widescreen plates.
    let cols = ((count as f32 * (w as f32 / h.max(1) as f32)).sqrt().ceil() as usize)
        .clamp(1, count)
        .max(1);
    let rows = ((count + cols - 1) / cols).max(1);
    let mut cell_used = vec![false; cols * rows];
    // Candidate generation already rejects flat regions; this floor only
    // avoids choosing numerical noise when a cell has no real structure.
    let min_response = 1e-5_f32;

    for candidate in &candidates {
        if kept.len() >= count {
            break;
        }
        if candidate.0 < min_response {
            continue;
        }
        let cx = ((candidate.1.max(0) as usize) * cols / w.max(1)).min(cols - 1);
        let cy = ((candidate.2.max(0) as usize) * rows / h.max(1)).min(rows - 1);
        let cell = cy * cols + cx;
        if cell_used[cell] || occupied(&kept, &buckets, candidate) {
            continue;
        }
        cell_used[cell] = true;
        buckets
            .entry((candidate.1 / cell_size, candidate.2 / cell_size))
            .or_default()
            .push(kept.len());
        kept.push(candidate.clone());
    }
    for candidate in &candidates {
        if kept.len() >= count {
            break;
        }
        if candidate.0 >= min_response && !occupied(&kept, &buckets, candidate) {
            buckets
                .entry((candidate.1 / cell_size, candidate.2 / cell_size))
                .or_default()
                .push(kept.len());
            kept.push(candidate.clone());
        }
    }
    kept.into_iter()
        .map(|(response, x, y)| Feature {
            pos: px_to_norm([x as f32, y as f32], [w, h]),
            strength: (response / strongest).clamp(0.0, 1.0),
        })
        .collect()
}

/// Per-frame statistics used to score each track after an analysis.
#[derive(Clone, Debug, Default)]
pub struct TrackQuality {
    pub score_sum: Vec<f32>,
    pub score_count: Vec<usize>,
    pub held: Vec<usize>,
    pub stopped: Vec<usize>,
    pub frames: Vec<usize>,
    pub round_trip_error: Vec<Option<f32>>,
    /// Frames written by the forward/backward analysis, for the final rewrite.
    pub written_frames: Vec<i32>,
}

impl TrackQuality {
    pub fn new(track_count: usize) -> Self {
        let mut out = Self::default();
        out.ensure_tracks(track_count);
        out
    }

    pub fn ensure_tracks(&mut self, track_count: usize) {
        self.score_sum.resize(track_count, 0.0);
        self.score_count.resize(track_count, 0);
        self.held.resize(track_count, 0);
        self.stopped.resize(track_count, 0);
        self.frames.resize(track_count, 0);
        self.round_trip_error.resize(track_count, None);
    }

    /// Accumulate one analysed frame. Held and stopped samples never count as
    /// measurements: their stored position is an extrapolation, not a match.
    pub fn observe(&mut self, matches: &[Match], frame: i32) {
        self.ensure_tracks(matches.len());
        self.written_frames.push(frame);
        for (i, m) in matches.iter().enumerate() {
            self.frames[i] += 1;
            if m.held {
                self.held[i] += 1;
            }
            if m.stop {
                self.stopped[i] += 1;
            }
            if !m.held && !m.stop && m.score.is_finite() {
                self.score_sum[i] += m.score.max(0.0);
                self.score_count[i] += 1;
            }
        }
    }

    /// Install round-trip errors measured from the two shot endpoints.
    pub fn set_round_trip_errors(&mut self, errors: &[Option<f32>]) {
        self.ensure_tracks(errors.len());
        for (slot, error) in self.round_trip_error.iter_mut().zip(errors) {
            *slot = *error;
        }
    }

    /// Relevance of every track, clamped to `[0, 1]`.
    pub fn relevance(&self, tolerance_px: f32) -> Vec<f32> {
        let tolerance = if tolerance_px.is_finite() && tolerance_px > 0.0 {
            tolerance_px
        } else {
            1.0
        };
        let count = self.score_sum.len();
        (0..count)
            .map(|i| {
                let frames = self.frames[i].max(1) as f32;
                let match_quality = if self.score_count[i] > 0 {
                    (self.score_sum[i] / self.score_count[i] as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let invalid = (self.held[i] + self.stopped[i]).min(frames as usize) as f32;
                let valid_ratio = ((frames - invalid) / frames).clamp(0.0, 1.0);
                let hold_penalty = 1.0 - (self.held[i] as f32 / frames).clamp(0.0, 1.0);
                let stop_penalty = (self.stopped[i] as f32 / frames).clamp(0.0, 1.0);
                let raw_agreement = match self.round_trip_error.get(i).copied().flatten() {
                    Some(error) if error.is_finite() => {
                        (1.0 - error.max(0.0) / tolerance).clamp(0.0, 1.0)
                    }
                    _ => 1.0,
                };
                // A track with no valid measurements cannot claim a good
                // round trip. Gating by the valid ratio also makes a fully
                // held track score zero instead of retaining neutral credit.
                let agreement = raw_agreement * valid_ratio;
                (0.45 * match_quality
                    + 0.20 * valid_ratio
                    + 0.20 * agreement
                    + 0.15 * hold_penalty
                    - 0.30 * stop_penalty)
                    .clamp(0.0, 1.0)
            })
            .collect()
    }
}

/// Pixel distance between two normalised track positions at a given size.
pub fn track_distance_px(a: [f32; 2], b: [f32; 2], dim: [usize; 2]) -> f32 {
    let sx = dim[0].saturating_sub(1).max(1) as f32;
    let sy = dim[1].saturating_sub(1).max(1) as f32;
    ((a[0] - b[0]) * sx).hypot((a[1] - b[1]) * sy)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "diagnostic on the local CameraTrack_V01 comp"]
    fn camera_track_comp_feature_distribution() {
        use crate::model::Project;

        let path = std::path::Path::new(
            r"C:\Users\MU\Documents\Strata\Workspace\shaker\Comps\CameraTrack_V01.noda",
        );
        let project = Project::load(path).expect("CameraTrack_V01.noda should load");
        let source = project
            .graph
            .node(11)
            .and_then(|n| n.inputs.first().copied().flatten())
            .expect("Camera Tracker should have an input");
        let mut renderer = crate::engine::Renderer::new();
        let image = renderer
            .render(&project.graph, source, 0, &project.format)
            .expect("Contrast plate should render");
        let features = detect_features(&image, 64, 24.0, [10, 10]);
        let mut cells = [0usize; 16];
        for f in &features {
            let cx = (f.pos[0] * 4.0).floor() as usize;
            let cy = (f.pos[1] * 4.0).floor() as usize;
            cells[cy.min(3) * 4 + cx.min(3)] += 1;
        }
        println!("source={source} image={}x{} features={}", image.w, image.h, features.len());
        println!("4x4 cells: {:?} empty={}", cells, cells.iter().filter(|c| **c == 0).count());
        let positions: Vec<[f32; 2]> = features.iter().map(|f| f.pos).collect();
        println!("positions={positions:?}");
        assert!(!features.is_empty());
    }

    #[test]
    fn auto_track_accepts_300_points_and_stays_deterministic() {
        let dim = [320usize, 180usize];
        let mut img = blank(dim[0], dim[1]);
        for y in 0..dim[1] {
            for x in 0..dim[0] {
                let v = 0.15 + 0.7 * ((x * 17 + y * 31) % 11) as f32 / 10.0;
                img.px[y * dim[0] + x] = [v, v * 0.95, v * 0.9, 1.0];
            }
        }
        let first = detect_features(&img, 300, 4.0, [3, 3]);
        let second = detect_features(&img, 300, 4.0, [3, 3]);
        assert_eq!(first.len(), 300, "requested 300 trackers, got {}", first.len());
        let positions: Vec<[f32; 2]> = first.iter().map(|f| f.pos).collect();
        let repeated: Vec<[f32; 2]> = second.iter().map(|f| f.pos).collect();
        assert_eq!(positions, repeated, "parallel feature detection must be deterministic");
        let mut cells = [0usize; 16];
        for p in &positions {
            let cx = (p[0] * 4.0).floor() as usize;
            let cy = (p[1] * 4.0).floor() as usize;
            cells[cy.min(3) * 4 + cx.min(3)] += 1;
        }
        assert!(cells.iter().all(|c| *c > 0), "300 points must cover the frame: {cells:?}");
    }

    #[test]
    fn pattern_tracker_steps_300_points_in_point_order() {
        let dim = [320usize, 180usize];
        let mut reference = blank(dim[0], dim[1]);
        for y in 0..dim[1] {
            for x in 0..dim[0] {
                // Non-periodic hash: periodic noise has many equally good
                // matches at a 3 px offset and cannot test subpixel recovery.
                let mut h = (x as u64).wrapping_mul(0x9E37_79B1)
                    ^ (y as u64).wrapping_mul(0x85EB_CA6B);
                h ^= h >> 13;
                h = h.wrapping_mul(0xC2B2_AE35);
                h ^= h >> 16;
                let v = 0.1 + 0.8 * ((h & 0xffff) as f32 / 65535.0);
                reference.px[y * dim[0] + x] = [v, v * 0.95, v * 0.9, 1.0];
            }
        }
        let mut current = reference.clone();
        for y in 0..dim[1] {
            for x in 3..dim[0] {
                current.px[y * dim[0] + x] = reference.px[y * dim[0] + x - 3];
            }
        }
        let points: Vec<[f32; 2]> = (0..15)
            .flat_map(|row| {
                (0..20).map(move |col| {
                    norm([30.0 + col as f32 * 13.0, 20.0 + row as f32 * 9.0], dim)
                })
            })
            .collect();
        assert_eq!(points.len(), 300);
        let mut opts = options();
        opts.pattern_radius = [3, 3];
        opts.search_half = [8, 8];
        let mut a = PatternTracker::new(&reference, &points, opts);
        let mut b = PatternTracker::new(&reference, &points, opts);
        let first = a.step(&reference, &current, opts);
        let second = b.step(&reference, &current, opts);
        assert_eq!(first.len(), 300);
        for (i, (m, n)) in first.iter().zip(&second).enumerate() {
            assert_eq!(m.pos, n.pos, "point {i} changed between identical runs");
        }
        let recovered = first
            .iter()
            .zip(&points)
            .filter(|(m, p)| {
                let found = norm_to_px(m.pos, dim);
                let expected = norm_to_px(**p, dim);
                (found[0] - expected[0] - 3.0).abs() < 1.5
                    && (found[1] - expected[1]).abs() < 1.5
            })
            .count();
        assert!(recovered > 250, "only {recovered}/300 points followed the shift");
    }

    #[test]
    #[ignore = "throughput benchmark for 300 trackers"]
    fn auto_track_300_point_cost_breakdown() {
        let dim = [1920usize, 1080usize];
        let mut reference = blank(dim[0], dim[1]);
        for y in 0..dim[1] {
            for x in 0..dim[0] {
                let mut h = (x as u64).wrapping_mul(0x9E37_79B1)
                    ^ (y as u64).wrapping_mul(0x85EB_CA6B);
                h ^= h >> 13;
                h = h.wrapping_mul(0xC2B2_AE35);
                h ^= h >> 16;
                let v = 0.1 + 0.8 * ((h & 0xffff) as f32 / 65535.0);
                reference.px[y * dim[0] + x] = [v, v * 0.95, v * 0.9, 1.0];
            }
        }
        let started = std::time::Instant::now();
        let features = detect_features(&reference, 300, 24.0, [10, 10]);
        let detect_ms = started.elapsed().as_secs_f64() * 1000.0;
        let points: Vec<[f32; 2]> = features.iter().map(|f| f.pos).collect();
        let opts = options();
        let mut tracker = PatternTracker::new(&reference, &points, opts);
        let mut current = reference.clone();
        for y in 0..dim[1] {
            for x in 0..dim[0] - 3 {
                current.px[y * dim[0] + x] = reference.px[y * dim[0] + x + 3];
            }
        }
        let started = std::time::Instant::now();
        let matches = tracker.step(&reference, &current, opts);
        let step_ms = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "features={} detect_ms={detect_ms:.1} step_ms={step_ms:.1} total_ms={:.1}",
            features.len(),
            detect_ms + step_ms
        );
        assert_eq!(matches.len(), 300);
    }

    fn options() -> PatternOptions {
        PatternOptions {
            pattern_radius: [6, 6],
            search_half: [20, 20],
            predict: 1.0,
            min_score: 0.8,
            min_margin: 0.1,
            score: metric::ZNCC,
            action: 0,
            blur: 0.0,
            ref_mode: 0,
        }
    }

    fn blank(w: usize, h: usize) -> Image {
        Image::filled(w, h, [0.02, 0.02, 0.02, 1.0])
    }

    fn textured_square(img: &mut Image, cx: i32, cy: i32, half: i32, gain: f32) {
        for y in (cy - half)..=(cy + half) {
            for x in (cx - half)..=(cx + half) {
                let lx = x - cx;
                let ly = y - cy;
                let t = (lx * 61 + ly * 47 + lx * ly * 13).rem_euclid(17) as f32;
                let v = 0.42 + 0.028 * t + gain;
                if x >= 0 && y >= 0 && (x as usize) < img.w && (y as usize) < img.h {
                    img.px[y as usize * img.w + x as usize] = [v, v * 0.95, v * 0.9, 1.0];
                }
            }
        }
    }

    fn norm(p: [f32; 2], dim: [usize; 2]) -> [f32; 2] {
        px_to_norm(p, dim)
    }

    fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
    }

    #[test]
    fn translated_square_is_recovered() {
        let dim = [128usize, 128usize];
        let mut reference = blank(dim[0], dim[1]);
        textured_square(&mut reference, 60, 60, 10, 0.0);
        let mut current = blank(dim[0], dim[1]);
        textured_square(&mut current, 72, 60, 10, 0.0);

        let start = norm([60.0, 60.0], dim);
        let mut tracker = PatternTracker::new(&reference, &[start], options());
        tracker.set_positions(&[start], None);
        let matches = tracker.step(&reference, &current, options());
        let found = norm_to_px(matches[0].pos, dim);
        assert!(distance(found, [72.0, 60.0]) < 1.0, "found {:?}", found);
    }

    #[test]
    fn zncc_survives_uniform_brightness_change() {
        let dim = [128usize, 128usize];
        let mut reference = blank(dim[0], dim[1]);
        textured_square(&mut reference, 60, 60, 10, 0.0);
        let mut current = blank(dim[0], dim[1]);
        textured_square(&mut current, 64, 58, 10, 0.12);

        let start = norm([60.0, 60.0], dim);
        let mut tracker = PatternTracker::new(&reference, &[start], options());
        tracker.set_positions(&[start], None);
        let matches = tracker.step(&reference, &current, options());
        let found = norm_to_px(matches[0].pos, dim);
        assert!(distance(found, [64.0, 58.0]) < 1.0, "found {:?}", found);
        assert!(matches[0].score > 0.9, "score {}", matches[0].score);
    }

    #[test]
    fn decoy_does_not_pull_the_track() {
        let dim = [128usize, 128usize];
        let mut opts = options();
        opts.pattern_radius = [4, 4];
        opts.search_half = [20, 20];

        let mut reference = blank(dim[0], dim[1]);
        textured_square(&mut reference, 60, 60, 6, 0.0);
        let mut current = blank(dim[0], dim[1]);
        textured_square(&mut current, 60, 60, 6, 0.0);
        textured_square(&mut current, 76, 60, 6, 0.0);

        let start = norm([60.0, 60.0], dim);
        let mut tracker = PatternTracker::new(&reference, &[start], opts);
        tracker.set_positions(&[start], None);
        let matches = tracker.step(&reference, &current, opts);
        let found = norm_to_px(matches[0].pos, dim);
        assert!(distance(found, [60.0, 60.0]) < 1.0, "found {:?}", found);
        // A verified peak on the prediction wins an equal-score tie; that is
        // a resolved match, not a low-confidence hold.
        assert!(!matches[0].held);
    }

    #[test]
    fn off_frame_positions_stay_in_range() {
        assert_eq!(clamp_track_position([f32::NAN, f32::INFINITY]), [0.5, 0.5]);
        let clamped = clamp_track_position([2.7, -3.1]);
        assert_eq!(clamped, [TRACK_COORD_MAX, TRACK_COORD_MIN]);

        let dim = [64usize, 64usize];
        let reference = blank(dim[0], dim[1]);
        let current = blank(dim[0], dim[1]);
        let start = norm([62.0, 62.0], dim);
        let moved = norm([90.0, -20.0], dim);
        let mut opts = options();
        opts.action = 3;
        let mut tracker = PatternTracker::new(&reference, &[start], opts);
        tracker.set_positions(&[moved], None);
        let matches = tracker.step(&reference, &current, opts);
        for m in matches {
            assert!(m.pos[0] >= TRACK_COORD_MIN && m.pos[0] <= TRACK_COORD_MAX);
            assert!(m.pos[1] >= TRACK_COORD_MIN && m.pos[1] <= TRACK_COORD_MAX);
        }
    }

    #[test]
    fn homography_round_trips_four_points() {
        let src = [
            [0.0f32, 0.0],
            [100.0, 0.0],
            [100.0, 80.0],
            [0.0, 80.0],
        ];
        let dst = [
            [12.0f32, 24.0],
            [132.0, 16.0],
            [121.0, 96.0],
            [4.0, 86.0],
        ];
        let h = homography(&src, &dst).expect("homography should exist");
        for i in 0..4 {
            let p = apply_homography(&h, src[i]);
            assert!(distance(p, dst[i]) < 0.5, "forward {:?} vs {:?}", p, dst[i]);
        }
        let inverse = invert_homography(&h).expect("inverse should exist");
        for i in 0..4 {
            let p = apply_homography(&inverse, dst[i]);
            assert!(distance(p, src[i]) < 0.5, "inverse {:?} vs {:?}", p, src[i]);
        }
    }

    #[test]
    fn model_degrades_to_similarity() {
        assert_eq!(effective_model(5, 2), 3);
        assert_eq!(effective_model(4, 2), 3);
        assert_eq!(effective_model(5, 4), 5);
        assert_eq!(effective_model(3, 1), 0);
    }

    #[test]
    fn stop_action_sets_both_flags() {
        let dim = [64usize, 64usize];
        let mut reference = blank(dim[0], dim[1]);
        textured_square(&mut reference, 32, 32, 8, 0.0);
        let current = Image::filled(dim[0], dim[1], [0.0, 0.0, 0.0, 0.0]);

        let mut opts = options();
        opts.action = 4;
        opts.min_score = 0.95;
        let start = norm([32.0, 32.0], dim);
        let mut tracker = PatternTracker::new(&reference, &[start], opts);
        tracker.set_positions(&[start], None);
        let matches = tracker.step(&reference, &current, opts);
        assert!(matches[0].stop);
        assert!(matches[0].held);
    }

    #[test]
    fn planar_grid_is_row_major() {
        let quad = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let grid = planar_grid(&quad, 3);
        assert_eq!(grid.len(), 9);
        assert_eq!(grid[0], [0.0, 0.0]);
        assert_eq!(grid[2], [1.0, 0.0]);
        assert_eq!(grid[6], [0.0, 1.0]);
        assert_eq!(grid[8], [1.0, 1.0]);
        assert_eq!(grid[4], [0.5, 0.5]);
    }

    #[test]
    fn flat_image_has_no_auto_track_candidates() {
        let image = blank(64, 64);
        assert!(detect_features(&image, 10, 8.0, [4, 4]).is_empty());
    }

    #[test]
    fn auto_track_spreads_points_beyond_the_strongest_band() {
        let (w, h) = (256usize, 256usize);
        let mut image = Image::filled(w, h, [0.02, 0.02, 0.02, 1.0]);
        for y in 0..h {
            for x in 0..w {
                let checker = ((x / 8) + (y / 8)) % 2 == 0;
                // The top half is strongly textured; the bottom half keeps
                // weaker but real corners that a global ranking would skip.
                let v = if y < h / 2 {
                    if checker { 1.0 } else { 0.0 }
                } else if checker {
                    0.26
                } else {
                    0.22
                };
                image.px[y * w + x] = [v, v, v, 1.0];
            }
        }
        let features = detect_features(&image, 16, 8.0, [4, 4]);
        let top = features.iter().filter(|f| f.pos[1] < 0.5).count();
        let bottom = features.iter().filter(|f| f.pos[1] >= 0.5).count();
        assert!(top > 0, "no features in the strong half");
        assert!(bottom > 0, "all features collapsed into the strong half");
        assert_eq!(features.len(), 16);
    }

    #[test]
    fn auto_track_detects_separated_features_deterministically() {
        let dim = [96usize, 96usize];
        let mut reference = blank(dim[0], dim[1]);
        for (x, y) in [(20, 20), (50, 30), (72, 70)] {
            textured_square(&mut reference, x, y, 5, 0.0);
        }
        let first = detect_features(&reference, 3, 12.0, [4, 4]);
        let second = detect_features(&reference, 3, 12.0, [4, 4]);
        assert_eq!(first, second, "candidate order must be deterministic");
        assert_eq!(first.len(), 3, "three distinct patches were seeded");
        for (a, b) in first.iter().zip(second.iter()) {
            assert_eq!(a.pos, b.pos);
            assert!((a.strength - 1.0).abs() < 1e-6 || a.strength > 0.0);
        }
        for pair in first.windows(2) {
            let d = track_distance_px(pair[0].pos, pair[1].pos, dim);
            assert!(d >= 12.0, "candidates too close: {d}");
        }
    }

    #[test]
    fn relevance_rewards_stable_tracks_and_penalises_holds_and_stops() {
        let stable_matches: Vec<Match> = (0..10)
            .map(|_| Match { pos: [0.5, 0.5], score: 0.95, stop: false, held: false })
            .collect();
        let held_matches: Vec<Match> = (0..10)
            .map(|_| Match { pos: [0.5, 0.5], score: 0.1, stop: false, held: true })
            .collect();
        let mut stopped_matches = stable_matches.clone();
        for m in stopped_matches.iter_mut().skip(5) {
            m.score = 0.1;
            m.stop = true;
            m.held = true;
        }

        let mut stable = TrackQuality::new(1);
        for m in &stable_matches {
            stable.observe(std::slice::from_ref(m), 0);
        }
        stable.set_round_trip_errors(&[Some(0.0)]);

        let mut held = TrackQuality::new(1);
        for m in &held_matches {
            held.observe(std::slice::from_ref(m), 0);
        }
        held.set_round_trip_errors(&[Some(0.0)]);

        let mut stopped = TrackQuality::new(1);
        for m in &stopped_matches {
            stopped.observe(std::slice::from_ref(m), 0);
        }
        stopped.set_round_trip_errors(&[Some(0.0)]);

        let stable_score = stable.relevance(8.0)[0];
        let held_score = held.relevance(8.0)[0];
        let stopped_score = stopped.relevance(8.0)[0];
        assert!(stable_score > 0.94, "stable score {stable_score}");
        assert!(held_score < 0.2, "held score {held_score}");
        assert!(stopped_score < stable_score - 0.2, "stopped score {stopped_score}");
    }

    #[test]
    fn round_trip_error_reduces_relevance() {
        let mut quality = TrackQuality::new(1);
        for _ in 0..8 {
            quality.observe(
                &[Match { pos: [0.5, 0.5], score: 0.9, stop: false, held: false }],
                1,
            );
        }
        quality.set_round_trip_errors(&[Some(0.0)]);
        let exact = quality.relevance(8.0)[0];
        quality.set_round_trip_errors(&[Some(8.0)]);
        let drifted = quality.relevance(8.0)[0];
        assert!(exact > drifted + 0.15, "exact {exact} vs drifted {drifted}");
    }

    #[test]
    fn backwards_check_rejects_a_match_absent_from_the_previous_frame() {
        let dim = [128usize, 128usize];
        let mut reference = blank(dim[0], dim[1]);
        textured_square(&mut reference, 60, 60, 8, 0.0);
        // The previous frame has lost the feature entirely; the current frame
        // still contains an exact copy of the reference patch far enough away
        // to be a tempting false positive.
        let previous = blank(dim[0], dim[1]);
        let mut current = blank(dim[0], dim[1]);
        textured_square(&mut current, 78, 60, 8, 0.0);

        let mut opts = options();
        opts.pattern_radius = [8, 8];
        opts.search_half = [20, 20];
        opts.min_score = 0.7;
        opts.min_margin = 0.0;
        opts.blur = 0.0;

        let start = norm([60.0, 60.0], dim);
        let mut tracker = PatternTracker::new(&reference, &[start], opts);
        let matches = tracker.step(&previous, &current, opts);
        assert!(matches[0].held, "unverified match should hold");
        let got = norm_to_px(matches[0].pos, dim);
        assert!(distance(got, [60.0, 60.0]) < 1.0, "moved to {got:?}");
    }

    #[test]
    fn planar_fit_ignores_outlier_grid_matches() {
        let dim = [1000usize, 1000usize];
        let quad = [
            [0.2, 0.2],
            [0.8, 0.2],
            [0.8, 0.8],
            [0.2, 0.8],
        ];
        let grid = planar_grid(&quad, 4);
        let shift = [0.04, 0.02];
        let matches: Vec<Match> = grid
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let pos = if i == 5 {
                    [0.95, 0.95]
                } else {
                    [p[0] + shift[0], p[1] + shift[1]]
                };
                Match {
                    pos,
                    score: 0.9,
                    stop: false,
                    held: false,
                }
            })
            .collect();

        let corners = fit_planar(&grid, &matches, quad, quad, dim, [16, 16], 0.5);
        for i in 0..4 {
            let dx = (corners[i][0] - (quad[i][0] + shift[0])) * dim[0] as f32;
            let dy = (corners[i][1] - (quad[i][1] + shift[1])) * dim[1] as f32;
            assert!(
                dx.abs() < 24.0 && dy.abs() < 24.0,
                "corner {i} escaped to {:?} (dx {dx}, dy {dy})",
                corners[i]
            );
        }
    }

    #[test]
    fn planar_fit_holds_the_previous_quad_without_confident_matches() {
        let dim = [1000usize, 1000usize];
        let quad = [
            [0.2, 0.2],
            [0.8, 0.2],
            [0.8, 0.8],
            [0.2, 0.8],
        ];
        let grid = planar_grid(&quad, 3);
        let matches: Vec<Match> = grid
            .iter()
            .map(|_| Match {
                pos: [0.5, 0.5],
                score: 0.1,
                stop: false,
                held: true,
            })
            .collect();
        let previous = [
            [0.22, 0.21],
            [0.82, 0.21],
            [0.82, 0.81],
            [0.22, 0.81],
        ];
        let corners = fit_planar(&grid, &matches, quad, previous, dim, [16, 16], 0.5);
        assert_eq!(corners, previous);
    }

    /// Reproducible cost measurement for the supplied 4K tracking sequence.
    /// Run with `cargo test --lib track3d_source_cost_breakdown -- --ignored --nocapture`.
    /// Set `NODA_TRACK3D_SOURCE` to use another sequence folder.
    #[test]
    #[ignore = "benchmark: needs the supplied 4K EXR sequence"]
    fn track3d_source_cost_breakdown() {
        use crate::engine::{exr_io, tracking3d};
        use std::time::{Duration, Instant};

        let dir = std::env::var("NODA_TRACK3D_SOURCE").unwrap_or_else(|_| {
            r"C:\Users\MU\Documents\Strata\Workspace\shaker\Track3DSource".to_string()
        });
        let count = std::env::var("NODA_TRACK3D_COUNT")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(6)
            .clamp(2, 73);
        let paths: Vec<String> = (0..count)
            .map(|offset| {
                let frame = 86400 + offset;
                std::path::Path::new(&dir)
                    .join(format!("Track3D_{frame:08}.exr"))
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        for path in &paths {
            assert!(std::path::Path::new(path).exists(), "missing {path}");
        }

        let t = Instant::now();
        let reference = exr_io::load(&paths[0], None, false).expect("decode reference");
        let mut decode = t.elapsed();

        let t = Instant::now();
        let features = detect_features(&reference, 20, 24.0, [10, 10]);
        let detect = t.elapsed();
        assert!(!features.is_empty(), "feature detector found no corners");

        let points: Vec<[f32; 2]> = features.iter().map(|f| f.pos).collect();
        let opts = PatternOptions {
            pattern_radius: [10, 10],
            search_half: [35, 35],
            predict: 1.0,
            min_score: 0.8,
            min_margin: 0.1,
            score: metric::ZNCC,
            action: 0,
            blur: 0.9,
            ref_mode: 0,
        };
        let mut tracker = PatternTracker::new(&reference, &points, opts);
        let mut observations = Vec::new();
        // The solver bootstraps from frame 0. Without the reference-frame
        // observations the first slot is empty and no two frames share a
        // track, so the benchmark silently reported zero solved cameras.
        for (track_id, pos) in points.iter().enumerate() {
            observations.push(tracking3d::TrackObservation::new(
                0, track_id, pos[0], pos[1],
            ));
        }
        let mut previous = reference;
        let mut track = Duration::ZERO;
        let mut held = 0usize;
        let mut score_sum = 0.0f32;
        let mut score_count = 0usize;
        for (frame, path) in paths.iter().enumerate().skip(1) {
            let t = Instant::now();
            let current = exr_io::load(path, None, false).expect("decode frame");
            decode += t.elapsed();
            let t = Instant::now();
            let matches = tracker.step(&previous, &current, opts);
            track += t.elapsed();
            held += matches.iter().filter(|m| m.held).count();
            for m in &matches {
                score_sum += m.score;
                score_count += 1;
            }
            for (track_id, m) in matches.iter().enumerate() {
                observations.push(tracking3d::TrackObservation::new(
                    frame, track_id, m.pos[0], m.pos[1],
                ));
            }
            previous = current;
        }

        let settings = tracking3d::TrackSolverSettings {
            intrinsics: tracking3d::CameraIntrinsics::new(
                previous.w as f32,
                previous.h as f32,
                35.0,
                36.0,
            ),
            ..Default::default()
        };
        let t = Instant::now();
        let solved = tracking3d::solve_camera_tracks(&observations, paths.len(), &settings);
        let solve = t.elapsed();
        let cameras = solved
            .map(|s| s.poses.iter().filter(|pose| pose.is_some()).count())
            .unwrap_or(0);

        println!(
            "Track3DSource {} frames {}x{}: decode {:?} ({:?}/frame), detect {:?}, track {:?} ({:?}/frame), held {}/{}, mean score {:.3}, solve {:?}, cameras {}",
            paths.len(),
            previous.w,
            previous.h,
            decode,
            decode / (paths.len() as u32 - 1),
            detect,
            track,
            track / (paths.len() as u32 - 1),
            held,
            score_count,
            score_sum / score_count.max(1) as f32,
            solve,
            cameras
        );
    }
}
