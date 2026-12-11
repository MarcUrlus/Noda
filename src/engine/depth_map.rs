//! Monocular depth estimation for the native DepthMap node.
//!
//! Depth Anything V2 Small is the recommended learned provider: it is
//! Apache-2.0, runs on CPU, and accepts a `[1, 3, H, W]` sRGB tensor. The
//! model weights and the ONNX Runtime shared library are **never** downloaded
//! or bundled by Noda. The artist supplies both paths, either in the node
//! inspector or with `NODA_DEPTH_MODEL` / `NODA_ONNX_RUNTIME`. This keeps the
//! release permissive and lets the feature work offline once the files are in
//! place.
//!
//! The pure helpers in this module (size selection, preprocessing,
//! postprocessing and channel composition) are deliberately independent of
//! `ort` so they can be unit-tested without a model or runtime.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::engine::{linear_to_srgb, Image};
use rayon::prelude::*;

const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];
const EPS: f32 = 1.0e-6;
const CACHE_LIMIT: usize = 48;

/// Depth Anything uses multiples of 14 internally. Keep the working size on
/// that grid so an exported ONNX graph never has to pad a dynamic axis.
const PATCH: usize = 14;

/// Canonical export names for the permissive Depth Anything V2 Small model.
/// The official checkpoint is `depth_anything_v2_vits.pth`; an ONNX export of
/// that checkpoint is the recommended learned provider.
pub const DEPTH_MODEL_DA2_SMALL_FILES: &[&str] = &[
    "depth_anything_v2_vits.onnx",
    "depth_anything_v2_small.onnx",
    "depth-anything-v2-small.onnx",
    "Depth-Anything-V2-Small.onnx",
    "da2_small.onnx",
];
pub const DEPTH_MODEL_DA2_SMALL_LICENSE: &str = "Apache-2.0";

fn is_recommended_da2_small_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    DEPTH_MODEL_DA2_SMALL_FILES
        .iter()
        .any(|candidate| lower == *candidate)
        || (lower.contains("depth_anything_v2_vits") && lower.ends_with(".onnx"))
}

/// Parameters that change the depth estimate itself. Purely presentational
/// controls (RGB display mode, mix) are applied after estimation.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DepthParams {
    pub working_size: usize,
    pub invert: bool,
    pub normalize: bool,
    pub smooth: usize,
    pub cache: bool,
    pub finish: DepthFinish,
}

/// Matte refinement controls based on observable depth-mattee workflows. These
/// are applied after the shared normalization and inversion step.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DepthFinish {
    pub adjust_levels: bool,
    pub near_limit: f32,
    pub gamma: f32,
    pub postprocessing: bool,
    pub edge_blur: f32,
    pub contract_expand: f32,
}

impl Default for DepthFinish {
    fn default() -> Self {
        Self {
            adjust_levels: false,
            near_limit: 0.2,
            gamma: 1.0,
            postprocessing: false,
            edge_blur: 0.75,
            contract_expand: 0.0,
        }
    }
}

impl Default for DepthParams {
    fn default() -> Self {
        Self {
            working_size: 518,
            invert: true,
            normalize: true,
            smooth: 1,
            cache: true,
            finish: DepthFinish::default(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct DepthKey {
    node_id: u64,
    frame: i32,
    w: usize,
    h: usize,
    working_size: usize,
    invert: bool,
    normalize: bool,
    smooth: usize,
    provider: usize,
    method: usize,
    detail_bits: u32,
    model_key: String,
    adjust_levels: bool,
    near_bits: u32,
    gamma_bits: u32,
    postprocessing: bool,
    edge_bits: u32,
    ce_bits: u32,
}

/// How the depth estimate is shown in RGB. The Z channel is written for every
/// mode when `write_z` is enabled.
pub const DEPTH_OUTPUT_OPTIONS: &[&str] = &["Depth", "Depth Colour", "Pass Through"];
pub const DEPTH_OUTPUT_COLOUR: usize = 1;
pub const DEPTH_OUTPUT_PASS_THROUGH: usize = 2;
pub const DEPTH_Z_CHANNEL: &str = "Z";

/// Depth providers exposed by the node. ONNX with Depth Anything V2 Small is
/// the recommended learned path when its files are available; Procedural keeps
/// a new node usable with no model or runtime.
pub const DEPTH_PROVIDER_OPTIONS: &[&str] = &["Procedural", "ONNX"];
pub const DEPTH_PROVIDER_PROCEDURAL: usize = 0;
pub const DEPTH_PROVIDER_ONNX: usize = 1;

/// Pick the provider stored on a node. Explicit choices always win, so new
/// nodes keep the dependency-free Procedural default declared in their
/// parameter table. This fallback exists for imported or hand-written nodes
/// that omit the parameter: saved model/runtime text, or discoverable DA2 Small
/// files, select ONNX; otherwise the node stays self-contained on Procedural.
pub fn provider_for(node: &crate::model::Node) -> usize {
    if let Some(provider) = node.param("provider") {
        return (provider.value.as_i32().max(0) as usize)
            .min(DEPTH_PROVIDER_OPTIONS.len() - 1);
    }
    if !node.t("model").trim().is_empty() || !node.t("runtime").trim().is_empty() {
        return DEPTH_PROVIDER_ONNX;
    }
    if discover_model("").is_some() && discover_runtime("").is_some() {
        return DEPTH_PROVIDER_ONNX;
    }
    DEPTH_PROVIDER_PROCEDURAL
}

/// Pick a working resolution whose longest edge is close to `requested` and
/// whose edges are multiples of the model's patch size.
pub fn working_size(requested: usize, w: usize, h: usize) -> (usize, usize) {
    let target = requested.clamp(PATCH, 2048);
    let longest = w.max(h).max(1);
    let scale = target as f32 / longest as f32;
    let cap = ((target as f32 / PATCH as f32).ceil() as usize * PATCH).max(PATCH);
    let round = |v: usize| {
        let v = ((v as f32 * scale / PATCH as f32).round() as usize * PATCH).max(PATCH);
        v.min(cap)
    };
    (round(w.max(1)), round(h.max(1)))
}

/// Convert a project image into the sRGB NCHW tensor expected by Depth
/// Anything. Noda stores premultiplied linear RGBA, so alpha is removed first
/// and the transfer function is applied before ImageNet normalisation.
pub fn preprocess(img: &Image, tw: usize, th: usize) -> Vec<f32> {
    let mut data = vec![0.0f32; 3 * tw * th];
    let plane = tw * th;
    for y in 0..th {
        let sy = (y as f32 + 0.5) * img.h as f32 / th as f32 - 0.5;
        for x in 0..tw {
            let sx = (x as f32 + 0.5) * img.w as f32 / tw as f32 - 0.5;
            let p = img.sample(sx, sy, false);
            let inv_a = if p[3] > EPS { 1.0 / p[3] } else { 1.0 };
            for c in 0..3 {
                let linear = (p[c] * inv_a).max(0.0);
                let srgb = linear_to_srgb(linear).clamp(0.0, 1.0);
                data[c * plane + y * tw + x] = (srgb - MEAN[c]) / STD[c];
            }
        }
    }
    data
}

/// Bilinear sample of a model output plane. Model outputs use the same
/// top-left row order as Noda images; the ONNX exports used here do not flip V.
fn sample_plane(src: &[f32], sw: usize, sh: usize, x: f32, y: f32) -> f32 {
    if sw == 0 || sh == 0 || src.is_empty() {
        return 0.0;
    }
    let x = x.clamp(0.0, sw.saturating_sub(1) as f32);
    let y = y.clamp(0.0, sh.saturating_sub(1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(sw - 1);
    let y1 = (y0 + 1).min(sh - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let top = src[y0 * sw + x0] * (1.0 - fx) + src[y0 * sw + x1] * fx;
    let bottom = src[y1 * sw + x0] * (1.0 - fx) + src[y1 * sw + x1] * fx;
    top * (1.0 - fy) + bottom * fy
}

/// Separable box blur implemented with prefix sums so the cost is independent
/// of the requested radius. Shared with the NormalMap node, which smooths its
/// height field before taking slopes.
pub fn box_blur(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let r = radius.min(16).max(1);
    let mut tmp = vec![0.0f32; w * h];
    // Prefix sums make the cost independent of the radius. The window is
    // clamped at the edges, so a 2x2 image with radius 1 averages all four
    // samples rather than dropping one when the sliding index saturates.
    // Horizontal prefix sums are independent per row.
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let mut prefix = Vec::with_capacity(w + 1);
        prefix.push(0.0f64);
        for x in 0..w {
            let value = prefix[x] + src[y * w + x] as f64;
            prefix.push(value);
        }
        for x in 0..w {
            let lo = x.saturating_sub(r);
            let hi = (x + r).min(w - 1);
            row[x] = ((prefix[hi + 1] - prefix[lo]) / (hi - lo + 1) as f64) as f32;
        }
    });
    let mut out = vec![0.0f32; w * h];
    // Vertical prefix sums are independent per column. Compute each column in
    // parallel, then scatter it back into row-major order.
    let columns: Vec<Vec<f32>> = (0..w)
        .into_par_iter()
        .map(|x| {
            let mut prefix = Vec::with_capacity(h + 1);
            prefix.push(0.0f64);
            for y in 0..h {
                let value = prefix[y] + tmp[y * w + x] as f64;
                prefix.push(value);
            }
            let mut column = vec![0.0f32; h];
            for y in 0..h {
                let lo = y.saturating_sub(r);
                let hi = (y + r).min(h - 1);
                column[y] = ((prefix[hi + 1] - prefix[lo]) / (hi - lo + 1) as f64) as f32;
            }
            column
        })
        .collect();
    for (x, column) in columns.into_iter().enumerate() {
        for (y, value) in column.into_iter().enumerate() {
            out[y * w + x] = value;
        }
    }
    out
}

/// Robust 2%–98% range for relative depth normalization. A histogram keeps
/// the cost linear in the plane size while ignoring isolated bright or dark
/// pixels that would otherwise flatten the whole matte.
fn percentile_range(values: &[f32]) -> Option<(f32, f32)> {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    let mut count = 0usize;
    for &v in values {
        if v.is_finite() {
            lo = lo.min(v);
            hi = hi.max(v);
            count += 1;
        }
    }
    if count == 0 || !hi.is_finite() || !lo.is_finite() || hi <= lo {
        return None;
    }
    const BINS: usize = 1024;
    let mut hist = vec![0u32; BINS];
    let scale = (BINS - 1) as f32 / (hi - lo);
    for &v in values {
        if v.is_finite() {
            let idx = ((v - lo) * scale).round().max(0.0) as usize;
            hist[idx.min(BINS - 1)] += 1;
        }
    }
    let bin_value = |idx: usize| lo + idx as f32 * (hi - lo) / (BINS - 1) as f32;
    let low_target = (count as f64 * 0.02).floor() as u32;
    let high_target = (count as f64 * 0.98).ceil() as u32;
    let mut cum = 0u32;
    let mut low_idx = 0usize;
    let mut high_idx = BINS - 1;
    for (i, &n) in hist.iter().enumerate() {
        cum += n;
        if low_idx == 0 && cum >= low_target {
            low_idx = i;
        }
        if cum >= high_target {
            high_idx = i;
            break;
        }
    }
    let lo = bin_value(low_idx);
    let hi = bin_value(high_idx.max(low_idx));
    if hi > lo { Some((lo, hi)) } else { None }
}

/// Apply the observable matte refinement controls after normalization.
fn refine_matte(out: &mut [f32], w: usize, h: usize, finish: &DepthFinish) {
    if finish.adjust_levels {
        let near = finish.near_limit.clamp(0.0, 0.95);
        let gamma = if finish.gamma.is_finite() {
            finish.gamma.clamp(0.1, 2.0)
        } else {
            1.0
        };
        for v in out.iter_mut() {
            let x = ((*v - near) / (1.0 - near)).clamp(0.0, 1.0);
            *v = if (gamma - 1.0).abs() < 1.0e-6 {
                x
            } else {
                x.powf(gamma)
            };
        }
    }
    if finish.postprocessing {
        let radius = if finish.edge_blur.is_finite() {
            finish.edge_blur.clamp(0.0, 16.0).round() as usize
        } else {
            0
        };
        if radius > 0 {
            let blurred = box_blur(out, w, h, radius);
            out.copy_from_slice(&blurred);
        }
        let ce = if finish.contract_expand.is_finite() {
            finish.contract_expand.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        if ce.abs() > 1.0e-6 {
            let threshold = (0.5 - 0.08 * ce).clamp(0.05, 0.95);
            for v in out.iter_mut() {
                *v = ((*v - threshold) / (1.0 - threshold)).clamp(0.0, 1.0);
            }
        }
    }
    for v in out.iter_mut() {
        *v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    }
}

/// Resize a relative-depth estimate to the source image and map it to 0..1.
///
/// `normalize` uses robust per-frame 2%–98% percentiles. Without it the
/// unbounded estimate is compressed with `v / (1 + v)` so the result stays
/// inside the node's 0..1 range. Depth Anything predicts larger values for
/// nearer pixels; Noda's ZCompose treats smaller values as nearer, so
/// `invert` defaults to true.
pub fn postprocess(
    raw: &[f32],
    raw_w: usize,
    raw_h: usize,
    out_w: usize,
    out_h: usize,
    normalize: bool,
    invert: bool,
    smooth: usize,
) -> Vec<f32> {
    postprocess_with_finish(
        raw, raw_w, raw_h, out_w, out_h, normalize, invert, smooth, &DepthFinish::default(),
    )
}

/// Full post-processing path including optional matte refinement.
#[allow(clippy::too_many_arguments)]
pub fn postprocess_with_finish(
    raw: &[f32],
    raw_w: usize,
    raw_h: usize,
    out_w: usize,
    out_h: usize,
    normalize: bool,
    invert: bool,
    smooth: usize,
    finish: &DepthFinish,
) -> Vec<f32> {
    let mut out = vec![0.0f32; out_w * out_h];
    for y in 0..out_h {
        let sy = (y as f32 + 0.5) * raw_h as f32 / out_h as f32 - 0.5;
        for x in 0..out_w {
            let sx = (x as f32 + 0.5) * raw_w as f32 / out_w as f32 - 0.5;
            out[y * out_w + x] = sample_plane(raw, raw_w, raw_h, sx, sy);
        }
    }
    if normalize {
        if let Some((lo, hi)) = percentile_range(&out) {
            let span = hi - lo;
            for v in &mut out {
                *v = ((*v - lo) / span).clamp(0.0, 1.0);
            }
        } else {
            out.fill(0.5);
        }
    } else {
        for v in &mut out {
            let t = if v.is_finite() { v.max(0.0) } else { 0.0 };
            *v = t / (1.0 + t);
        }
    }
    if smooth > 0 {
        out = box_blur(&out, out_w, out_h, smooth);
    }
    if invert {
        for v in &mut out {
            *v = 1.0 - *v;
        }
    }
    for v in &mut out {
        *v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    }
    refine_matte(&mut out, out_w, out_h, finish);
    out
}

/// Five-stop colour ramp for the visual-only "Depth Colour" output. Values are
/// linear RGB so they survive the viewer's colour pipeline without a second
/// transfer-function conversion.
fn depth_colour(t: f32) -> [f32; 3] {
    const STOPS: [[f32; 3]; 5] = [
        [0.00, 0.00, 0.03],
        [0.18, 0.03, 0.42],
        [0.62, 0.10, 0.36],
        [0.96, 0.55, 0.12],
        [1.00, 0.98, 0.78],
    ];
    let t = t.clamp(0.0, 1.0) * (STOPS.len() - 1) as f32;
    let i = (t.floor() as usize).min(STOPS.len() - 2);
    let f = t - i as f32;
    let mut rgb = [0.0f32; 3];
    for c in 0..3 {
        rgb[c] = STOPS[i][c] * (1.0 - f) + STOPS[i + 1][c] * f;
    }
    rgb
}

/// Compose the depth estimate into an image. The result carries a `Z` sidecar
/// channel that ZCompose, Defocus and EXR output can read.
pub fn apply(img: &Image, depth: &[f32], output: usize, write_z: bool, mix: f32) -> Image {
    let mut out = img.clone();
    let mix = mix.clamp(0.0, 1.0);
    out.px
        .chunks_mut(1)
        .enumerate()
        .for_each(|(i, pixel)| {
            let before = pixel[0];
            let target = match output {
                DEPTH_OUTPUT_COLOUR => {
                    let rgb = depth_colour(depth.get(i).copied().unwrap_or(0.0));
                    [rgb[0], rgb[1], rgb[2], 1.0]
                }
                DEPTH_OUTPUT_PASS_THROUGH => before,
                _ => {
                    let d = depth.get(i).copied().unwrap_or(0.0);
                    [d, d, d, 1.0]
                }
            };
            for c in 0..4 {
                pixel[0][c] = before[c] + (target[c] - before[c]) * mix;
            }
        });
    if write_z {
        out.channels.insert(DEPTH_Z_CHANNEL.to_string(), depth.to_vec());
    }
    out
}

/// Look for a user-supplied ONNX model. Explicit inspector text and the
/// environment variable win; auto-discovery only accepts files that exist.
pub fn discover_model(explicit: &str) -> Option<PathBuf> {
    let explicit = explicit.trim();
    if !explicit.is_empty() {
        return Some(PathBuf::from(explicit));
    }
    if let Ok(value) = std::env::var("NODA_DEPTH_MODEL") {
        if !value.trim().is_empty() {
            return Some(PathBuf::from(value.trim()));
        }
    }
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            dirs.push(dir.to_path_buf());
            dirs.push(dir.join("models"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.clone());
        dirs.push(cwd.join("models"));
    }
    let nested: Vec<PathBuf> = dirs
        .iter()
        .flat_map(|base| {
            [
                base.join("Depth-Anything-V2-Small"),
                base.join("depth-anything-v2-small"),
            ]
        })
        .collect();
    dirs.extend(nested);

    for dir in dirs {
        for name in DEPTH_MODEL_DA2_SMALL_FILES.iter().copied().chain([
            "depth_anything_v2.onnx",
            "depth_anything.onnx",
        ]) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut matches: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("onnx"))
                        && path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| {
                                let lower = name.to_ascii_lowercase();
                                lower.contains("depth") || lower.contains("da2")
                            })
                })
                .collect();
            matches.sort_by_key(|path| {
                let recommended = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_recommended_da2_small_name);
                (!recommended, path.clone())
            });
            if let Some(path) = matches.into_iter().next() {
                return Some(path);
            }
        }
    }
    None
}

/// ONNX Runtime shared library names vary by platform. Noda loads the first
/// one it finds; ORT itself binds the library process-wide on first use.
pub fn discover_runtime(explicit: &str) -> Option<PathBuf> {
    let explicit = explicit.trim();
    if !explicit.is_empty() {
        return Some(PathBuf::from(explicit));
    }
    for key in ["NODA_ONNX_RUNTIME", "ORT_DYLIB_PATH"] {
        if let Ok(value) = std::env::var(key) {
            if !value.trim().is_empty() {
                return Some(PathBuf::from(value.trim()));
            }
        }
    }
    let names: &[&str] = if cfg!(target_os = "windows") {
        &["onnxruntime.dll"]
    } else if cfg!(target_os = "macos") {
        &["libonnxruntime.dylib", "libonnxruntime.so"]
    } else {
        &["libonnxruntime.so", "libonnxruntime.dylib"]
    };
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            dirs.push(dir.to_path_buf());
            dirs.push(dir.join("lib"));
            dirs.push(dir.join("runtime"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.clone());
        dirs.push(cwd.join("lib"));
    }
    for dir in dirs {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// A friendly one-line description of what is still missing, used in the
/// renderer log and the inspector tooltip.
pub fn setup_hint(model: &str, runtime: &str) -> String {
    let model = discover_model(model);
    let runtime = discover_runtime(runtime);
    let recommended = format!(
        "recommended: depth_anything_v2_vits.onnx ({})",
        DEPTH_MODEL_DA2_SMALL_LICENSE
    );
    match (model, runtime) {
        (Some(_), Some(_)) => "DepthMap is ready".into(),
        (None, Some(_)) => format!(
            "DepthMap needs an ONNX model: set Model or NODA_DEPTH_MODEL; {recommended}"
        ),
        (Some(_), None) => {
            "DepthMap needs ONNX Runtime: set Runtime or NODA_ONNX_RUNTIME".into()
        }
        (None, None) => format!(
            "DepthMap needs a depth ONNX model and ONNX Runtime shared library; {recommended}"
        ),
    }
}

/// Owns the ORT session and a small cache of finished depth planes. Kept on
/// the renderer so scrubbing a shot does not re-run inference for every frame.
pub struct DepthEngine {
    session: Option<ort::session::Session>,
    input_name: String,
    output_name: String,
    model_key: String,
    runtime_key: String,
    failures: HashSet<String>,
    cache: HashMap<DepthKey, Vec<f32>>,
    order: VecDeque<DepthKey>,
}

impl Default for DepthEngine {
    fn default() -> Self {
        Self {
            session: None,
            input_name: String::new(),
            output_name: String::new(),
            model_key: String::new(),
            runtime_key: String::new(),
            failures: HashSet::new(),
            cache: HashMap::new(),
            order: VecDeque::new(),
        }
    }
}

impl DepthEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop cached planes when the footage cache is cleared on project open.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.order.clear();
    }

    fn ensure_session(&mut self, runtime: &Path, model: &Path) -> Result<(), String> {
        let runtime_key = runtime.to_string_lossy().into_owned();
        let model_key = model.to_string_lossy().into_owned();
        if self.session.is_some() && self.model_key == model_key && self.runtime_key == runtime_key {
            return Ok(());
        }
        // `ort::init_from` binds the runtime process-wide on the first call;
        // later calls reuse that library but still create a fresh environment.
        let env = ort::init_from(runtime)
            .map_err(|e| format!("load ONNX Runtime: {e}"))?
            .build()
            .map_err(|e| format!("create ONNX environment: {e}"))?;
        let mut builder = ort::session::Session::builder(&env)
            .map_err(|e| format!("create session builder: {e}"))?;
        let session = builder
            .commit_from_file(model)
            .map_err(|e| format!("load depth model: {e}"))?;
        let input_name = session
            .inputs()
            .first()
            .map(|o| o.name().to_string())
            .ok_or_else(|| "depth model has no input".to_string())?;
        let output_name = session
            .outputs()
            .iter()
            .find(|o| o.name().to_ascii_lowercase().contains("depth"))
            .or_else(|| session.outputs().first())
            .map(|o| o.name().to_string())
            .ok_or_else(|| "depth model has no output".to_string())?;
        self.session = Some(session);
        self.input_name = input_name;
        self.output_name = output_name;
        self.model_key = model_key;
        self.runtime_key = runtime_key;
        self.clear_cache();
        Ok(())
    }

    fn run(&mut self, tw: usize, th: usize, input: Vec<f32>) -> Result<(Vec<f32>, usize, usize), String> {
        let session = self.session.as_mut().ok_or_else(|| "depth session is not ready".to_string())?;
        let output_count = session.outputs().len();
        let tensor = ort::value::Tensor::from_array(([1i64, 3, th as i64, tw as i64], input))
            .map_err(|e| format!("build input tensor: {e}"))?;
        let outputs = session
            .run(ort::inputs![self.input_name.as_str() => tensor])
            .map_err(|e| format!("depth inference: {e}"))?;
        let value = match outputs.get(self.output_name.as_str()) {
            Some(value) => value,
            None if output_count > 0 => &outputs[0],
            None => return Err("depth model returned no output".into()),
        };
        let (shape, data) = value
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("read depth output: {e}"))?;
        let dims: &[i64] = &shape;
        if dims.len() < 2 {
            return Err(format!("unexpected depth output shape {shape}"));
        }
        let h = dims[dims.len() - 2].max(1) as usize;
        let w = dims[dims.len() - 1].max(1) as usize;
        if data.len() < w * h {
            return Err(format!("depth output has {} values, expected {}", data.len(), w * h));
        }
        Ok((data.to_vec(), w, h))
    }

    /// Estimate a 0..1 depth plane at the source image's resolution.
    ///
    /// Procedural providers need no model or runtime. The ONNX provider keeps
    /// the original setup hints and session cache for compatibility.
    #[allow(clippy::too_many_arguments)]
    pub fn estimate(
        &mut self,
        img: &Image,
        neighbours: &[Option<&Image>],
        node_id: u64,
        frame: i32,
        model_text: &str,
        runtime_text: &str,
        params: DepthParams,
        provider: usize,
        method: usize,
        detail: f32,
    ) -> Result<Vec<f32>, String> {
        let provider = provider.min(DEPTH_PROVIDER_OPTIONS.len() - 1);
        let method = method.min(crate::engine::procedural_depth::PROCEDURAL_METHOD_OPTIONS.len() - 1);
        let detail_bits = if detail.is_finite() {
            detail.clamp(0.0, 1.0).to_bits()
        } else {
            0.5f32.to_bits()
        };
        let detail = f32::from_bits(detail_bits);
        let bits = |v: f32, fallback: f32| {
            if v.is_finite() { v.to_bits() } else { fallback.to_bits() }
        };
        let finish = params.finish;
        let near_bits = bits(finish.near_limit, 0.2);
        let gamma_bits = bits(finish.gamma, 1.0);
        let edge_bits = bits(finish.edge_blur, 0.75);
        let ce_bits = bits(finish.contract_expand, 0.0);
        let model_key = if provider == DEPTH_PROVIDER_ONNX {
            discover_model(model_text)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let key = DepthKey {
            node_id,
            frame,
            w: img.w,
            h: img.h,
            working_size: params.working_size,
            invert: params.invert,
            normalize: params.normalize,
            smooth: params.smooth,
            provider,
            method,
            detail_bits,
            model_key: model_key.clone(),
            adjust_levels: finish.adjust_levels,
            near_bits,
            gamma_bits,
            postprocessing: finish.postprocessing,
            edge_bits,
            ce_bits,
        };
        if params.cache {
            if let Some(depth) = self.cache.get(&key) {
                self.order.retain(|k| *k != key);
                self.order.push_back(key);
                return Ok(depth.clone());
            }
        }
        let depth = if provider == DEPTH_PROVIDER_ONNX {
            let model = discover_model(model_text)
                .ok_or_else(|| setup_hint(model_text, runtime_text))?;
            let runtime = discover_runtime(runtime_text)
                .ok_or_else(|| setup_hint(model_text, runtime_text))?;
            let failure_key = format!("{}|{}", runtime.to_string_lossy(), model_key);
            if self.failures.contains(&failure_key) {
                return Err(format!("depth model {} failed previously", model.display()));
            }
            self.ensure_session(&runtime, &model).map_err(|e| {
                self.failures.insert(failure_key.clone());
                e
            })?;
            let (tw, th) = working_size(params.working_size, img.w, img.h);
            let input = preprocess(img, tw, th);
            let (raw, rw, rh) = self.run(tw, th, input).map_err(|e| {
                self.failures.insert(failure_key.clone());
                e
            })?;
            postprocess_with_finish(
                &raw,
                rw,
                rh,
                img.w,
                img.h,
                params.normalize,
                params.invert,
                params.smooth,
                &finish,
            )
        } else {
            let raw = crate::engine::procedural_depth::estimate(
                img,
                neighbours,
                &crate::engine::procedural_depth::ProceduralParams { method, detail },
            );
            postprocess_with_finish(
                &raw,
                img.w,
                img.h,
                img.w,
                img.h,
                params.normalize,
                params.invert,
                params.smooth,
                &finish,
            )
        };
        if params.cache {
            self.cache.insert(key.clone(), depth.clone());
            self.order.push_back(key);
            while self.order.len() > CACHE_LIMIT {
                if let Some(old) = self.order.pop_front() {
                    self.cache.remove(&old);
                }
            }
        }
        Ok(depth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: usize, h: usize) -> Vec<f32> {
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (x + y) as f32 / (w + h) as f32))
            .collect()
    }

    #[test]
    fn working_size_uses_patch_multiples_and_caps_the_longest_edge() {
        assert_eq!(working_size(518, 1920, 1080), (518, 294));
        assert_eq!(working_size(518, 100, 200), (266, 518));
        assert_eq!(working_size(7, 640, 480), (14, 14));
        let (w, h) = working_size(520, 4096, 2048);
        assert!(w <= 532 && h <= 532);
        assert_eq!(w % 14, 0);
        assert_eq!(h % 14, 0);
    }

    #[test]
    fn preprocess_builds_an_imagenet_normalised_nchw_tensor() {
        let mut img = Image::new(2, 2);
        img.px[0] = [1.0, 0.5, 0.0, 1.0];
        img.px[1] = [1.0, 0.5, 0.0, 1.0];
        img.px[2] = [1.0, 0.5, 0.0, 1.0];
        img.px[3] = [1.0, 0.5, 0.0, 1.0];
        let data = preprocess(&img, 2, 2);
        assert_eq!(data.len(), 12);
        let expect = |c: usize, v: f32| (v - MEAN[c]) / STD[c];
        assert!((data[0] - expect(0, 1.0)).abs() < 1.0e-5);
        assert!((data[4] - expect(1, linear_to_srgb(0.5))).abs() < 1.0e-5);
        assert!((data[8] - expect(2, 0.0)).abs() < 1.0e-5);
    }

    #[test]
    fn postprocess_normalises_resizes_and_inverts() {
        let raw = gradient(4, 4);
        let normal = postprocess(&raw, 4, 4, 2, 2, true, false, 0);
        assert_eq!(normal.len(), 4);
        assert!(normal[0] < normal[3]);
        assert!(normal.iter().all(|v| (0.0..=1.0).contains(v)));
        let inverted = postprocess(&raw, 4, 4, 2, 2, true, true, 0);
        for (a, b) in normal.iter().zip(inverted.iter()) {
            assert!((a + b - 1.0).abs() < 1.0e-5);
        }
    }

    #[test]
    fn robust_normalization_ignores_one_extreme_pixel() {
        let mut raw: Vec<f32> = (0..100).map(|i| i as f32 / 99.0).collect();
        raw.push(1000.0);
        let out = postprocess(&raw, raw.len(), 1, raw.len(), 1, true, false, 0);
        let mean = out.iter().sum::<f32>() / out.len() as f32;
        assert!(
            (0.35..0.65).contains(&mean),
            "mean={}, first={}, last={}",
            mean,
            out[0],
            out[out.len() - 1]
        );
    }

    #[test]
    fn matte_levels_brighten_midtones() {
        let raw = vec![0.0f32, 0.5, 1.0];
        let default_levels = postprocess_with_finish(
            &raw,
            3,
            1,
            3,
            1,
            false,
            false,
            0,
            &DepthFinish {
                adjust_levels: true,
                ..DepthFinish::default()
            },
        );
        let lower = postprocess_with_finish(
            &raw,
            3,
            1,
            3,
            1,
            false,
            false,
            0,
            &DepthFinish {
                adjust_levels: true,
                near_limit: 0.05,
                ..DepthFinish::default()
            },
        );
        let gamma = postprocess_with_finish(
            &raw,
            3,
            1,
            3,
            1,
            false,
            false,
            0,
            &DepthFinish {
                adjust_levels: true,
                gamma: 0.6,
                ..DepthFinish::default()
            },
        );
        assert!(
            lower[1] > default_levels[1],
            "default={}, lower={}",
            default_levels[1],
            lower[1]
        );
        assert!(
            gamma[1] > default_levels[1],
            "default={}, gamma={}",
            default_levels[1],
            gamma[1]
        );
    }

    #[test]
    fn edge_blur_and_contract_expand_refine_the_matte() {
        let mut raw = vec![0.0f32; 64];
        for y in 0..8 {
            for x in 4..8 {
                raw[y * 8 + x] = 1.0;
            }
        }
        let blurred = postprocess_with_finish(
            &raw,
            8,
            8,
            8,
            8,
            false,
            false,
            0,
            &DepthFinish {
                postprocessing: true,
                edge_blur: 4.0,
                ..DepthFinish::default()
            },
        );
        let boundary = (blurred[3] - blurred[4]).abs();
        assert!(blurred[3] > 0.0 && blurred[4] < 1.0);
        assert!(boundary < 1.0, "boundary={}", boundary);

        let ramp: Vec<f32> = (0..64).map(|i| i as f32 / 63.0).collect();
        let finish = |ce| DepthFinish {
            postprocessing: true,
            contract_expand: ce,
            ..DepthFinish::default()
        };
        let contract = postprocess_with_finish(&ramp, 8, 8, 8, 8, true, false, 0, &finish(-0.8));
        let expand = postprocess_with_finish(&ramp, 8, 8, 8, 8, true, false, 0, &finish(0.8));
        assert!(contract[40] < expand[40], "contract={}, expand={}", contract[40], expand[40]);
    }

    #[test]
    fn box_blur_clamps_edges_instead_of_dropping_samples() {
        let src = vec![0.0f32, 0.25, 0.5, 0.75];
        let out = box_blur(&src, 2, 2, 1);
        assert_eq!(out, vec![0.375, 0.375, 0.375, 0.375]);
    }

    #[test]
    fn smoothing_does_not_change_the_range() {
        let raw = gradient(8, 8);
        let smooth = postprocess(&raw, 8, 8, 8, 8, false, false, 3);
        assert_eq!(smooth.len(), 64);
        assert!(smooth.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn apply_writes_a_z_channel_and_honours_the_display_mode() {
        let mut img = Image::filled(2, 1, [0.2, 0.3, 0.4, 1.0]);
        img.channels.insert("other".into(), vec![9.0, 9.0]);
        let depth = vec![0.0, 1.0];
        let out = apply(&img, &depth, 0, true, 1.0);
        assert_eq!(out.px[0], [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(out.px[1], [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(out.channels.get(DEPTH_Z_CHANNEL), Some(&depth));
        assert_eq!(out.channels.get("other"), Some(&vec![9.0, 9.0]));

        let pass = apply(&img, &depth, DEPTH_OUTPUT_PASS_THROUGH, false, 1.0);
        assert_eq!(pass.px[0], img.px[0]);
        assert!(!pass.channels.contains_key(DEPTH_Z_CHANNEL));
    }

    #[test]
    fn explicit_paths_are_returned_without_a_filesystem_probe() {
        let model = discover_model("F:/models/depth.onnx").unwrap();
        assert_eq!(model.to_string_lossy(), "F:/models/depth.onnx");
        let runtime = discover_runtime("F:/models/onnxruntime.dll").unwrap();
        assert_eq!(runtime.to_string_lossy(), "F:/models/onnxruntime.dll");
    }

    #[test]
    fn recommended_depth_anything_v2_small_names_are_recognised() {
        for name in DEPTH_MODEL_DA2_SMALL_FILES {
            assert!(
                is_recommended_da2_small_name(name),
                "{name} must be recognised as the learned provider"
            );
        }
        assert!(is_recommended_da2_small_name(
            "my_depth_anything_v2_vits_export.onnx"
        ));
        assert!(!is_recommended_da2_small_name("depth_anything_v2_vitl.onnx"));
        assert!(!is_recommended_da2_small_name("unrelated.onnx"));
        assert_eq!(DEPTH_MODEL_DA2_SMALL_LICENSE, "Apache-2.0");
    }

    #[test]
    fn switching_procedural_method_bypasses_the_cached_plane() {
        let mut img = Image::filled(16, 16, [0.0, 0.0, 0.0, 1.0]);
        for y in 0..16 {
            for x in 0..16 {
                let v = if x < 8 {
                    if (x + y) % 2 == 0 { 0.9 } else { 0.1 }
                } else {
                    0.2 + 0.6 * x as f32 / 15.0
                };
                img.px[y * 16 + x] = [v, v, v, 1.0];
            }
        }
        let mut engine = DepthEngine::new();
        let params = DepthParams {
            cache: true,
            ..DepthParams::default()
        };
        let shading = engine
            .estimate(
                &img,
                &[],
                0,
                0,
                "",
                "",
                params,
                DEPTH_PROVIDER_PROCEDURAL,
                crate::engine::procedural_depth::METHOD_SHADING,
                0.5,
            )
            .unwrap();
        let focus = engine
            .estimate(
                &img,
                &[],
                0,
                0,
                "",
                "",
                params,
                DEPTH_PROVIDER_PROCEDURAL,
                crate::engine::procedural_depth::METHOD_FOCUS,
                0.5,
            )
            .unwrap();
        assert_ne!(shading, focus, "method changes must not reuse a cached plane");
    }

    #[test]
    fn changing_matte_levels_bypasses_the_cached_plane() {
        let mut img = Image::filled(16, 16, [0.0, 0.0, 0.0, 1.0]);
        for y in 0..16 {
            for x in 0..16 {
                let v = 0.2 + 0.6 * (x + y) as f32 / 30.0;
                img.px[y * 16 + x] = [v, v, v, 1.0];
            }
        }
        let mut engine = DepthEngine::new();
        let run = |engine: &mut DepthEngine, near_limit: f32| {
            engine
                .estimate(
                    &img,
                    &[],
                    0,
                    0,
                    "",
                    "",
                    DepthParams {
                        cache: true,
                        finish: DepthFinish {
                            adjust_levels: true,
                            near_limit,
                            ..DepthFinish::default()
                        },
                        ..DepthParams::default()
                    },
                    DEPTH_PROVIDER_PROCEDURAL,
                    crate::engine::procedural_depth::METHOD_LANDSCAPE,
                    0.5,
                )
                .unwrap()
        };
        let low = run(&mut engine, 0.05);
        let high = run(&mut engine, 0.60);
        assert_ne!(low, high, "matte levels must not reuse a cached plane");
    }
}
