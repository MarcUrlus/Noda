pub mod channel_tools;
pub mod color_lookup;
pub mod degrain;
pub mod deform;
pub mod deep;
pub mod deep_exr_io;
pub mod deep_ops;
pub mod depth_map;
pub mod dpx_io;
pub mod exr_io;
pub mod film_look;
pub mod filter_ops;
pub mod fonts;
pub mod keying;
pub mod lens;
pub mod normal_map;
pub mod ocio;
pub mod ops;
pub mod procedural_depth;
pub mod relight;
pub mod relight3d;
pub mod renderer_rt;
pub mod output;
pub mod channels_manager;
pub mod file_proxy;
pub mod fspy;
pub mod fbx;
#[deprecated(note = "Use engine::channels_manager; the node is Channels Manager")]
pub mod shuffle;
pub mod roto;
pub mod roto_brush;
pub mod scene;
pub mod sequence;
pub mod text;
pub mod tracking;
pub mod tracking3d;
pub mod tracking3d_adapter;
pub mod tracking3d_export;
pub mod tracking3d_solve;

pub use tracking3d_export::CameraExportKind;

pub mod uv_warp;
pub mod video;
pub mod warp;

pub use roto::{RotoLayerData, RotoShapeData};
pub use tracking::TrackDirection;

/// Which way a track export should be applied to an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackExportKind {
    /// Forward motion: move the element with the subject.
    MatchMove,
    /// Reverse motion: hold the subject still in frame.
    Stabilize,
}

/// One frame of a tracker's motion, decomposed into the channels Transform uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackTransformKey {
    pub frame: i32,
    pub x: f32,
    pub y: f32,
    pub angle: f32,
    pub scale_x: f32,
    pub scale_y: f32,
}

/// A keyed 2D transform extracted from a tracker. `pivot` is the reference
/// marker centroid in normalised image coordinates, where scale and rotation
/// should happen.
#[derive(Clone, Debug)]
pub struct TrackTransform {
    pub keys: Vec<TrackTransformKey>,
    pub pivot: [f32; 2],
}

use bytemuck::Zeroable;
use rayon::prelude::*;
use renderer_rt::{AovKind, BvhOptions, CancellationToken, RtCameraGpu, RtHdriGpu, RtSceneCpu};
use scene::particle_system::ParticleSimulator;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::model::custools::CustoolDefinition;
use crate::model::{
    multimerge_blend_key, multimerge_fg_mask_slot, multimerge_fg_slot,
    multimerge_foreground_count, multimerge_mask_channel_key, multimerge_mask_invert_key,
    multimerge_opacity_key, Format, Graph, Interp, MaskPoint, Node, NodeId, NodeKind, Project,
    Value,
};
use crate::ofx::{self, OfxValue};

use self::exr_io::CryptomatteSet;

const EPS: f32 = 1e-7;

/// Channel choices for the universal Mask input.
pub const MASK_CHANNEL_OPTIONS: &[&str] = &["Alpha", "Red", "Green", "Blue", "Luminance"];

/// How a Mask input combines with the node's own result.
pub const MASK_COMBINE_OPTIONS: &[&str] = &["Multiply", "Add", "Subtract"];

/// Depth sources shared by ZCompose and Z-aware Defocus. `Z Pass` reads a named
/// depth channel when one is present and falls back to luminance for greyscale
/// Z plates stored in RGB.
pub const DEPTH_SOURCE_OPTIONS: &[&str] = &[
    "Alpha",
    "Red",
    "Green",
    "Blue",
    "Luminance",
    "Z Pass",
];
pub const DEPTH_SOURCE_Z_PASS: usize = 5;

/// Backward-compatible names used by existing Defocus code and scripts.
pub const DEFOCUS_DEPTH_OPTIONS: &[&str] = DEPTH_SOURCE_OPTIONS;
pub const DEFOCUS_DEPTH_Z_PASS: usize = DEPTH_SOURCE_Z_PASS;

/// Speck follows Natron PIK's control vocabulary so PIK scripts read naturally.
pub const SPECK_SCREEN_OPTIONS: &[&str] = &["C-Green", "C-Blue", "Pick"];
pub const SPECK_COLOR_SCREEN_OPTIONS: &[&str] = &["Green", "Blue"];
pub const SPECK_REPLACE_OPTIONS: &[&str] = &["None", "Source", "Hard Color", "Soft Color"];
pub const SPECK_SOURCE_ALPHA_OPTIONS: &[&str] = &["Ignore", "Add to Inside Mask"];
pub const SPECK_COLORSPACE_OPTIONS: &[&str] = &[
    "Rec. 709",
    "Rec. 2020",
    "ACES AP0",
    "ACES AP1",
];
pub const SPECK_OUTPUT_OPTIONS: &[&str] = &[
    "Source",
    "Source Alpha",
    "Clean Plate",
    "Screen Matte",
    "Inside Mask",
    "Outside Mask",
    "Combined Matte",
    "Status",
    "Intermediate",
    "Premultiplied",
    "Unpremultiplied",
    "Composite",
];

/// Luminance formulas shared by ColorSuppress and Saturation.
pub const LUMA_MATH_OPTIONS: &[&str] = &[
    "Rec. 709",
    "Rec. 2020",
    "ACES AP0",
    "ACES AP1",
    "CCIR 601",
    "Average",
    "Max",
];

/// A full 1920x1080 f32 RGBA image is ~33 MB and a 4K one is ~132 MB. A
/// 4K comp routinely holds a dozen branched intermediates at once, so the old
/// 256 MB budget evicted live upstreams and re-rendered them on every edit.
/// Keep a full working set instead; the cache is LRU-trimmed and never grows
/// past this budget.
const MAX_CACHE_BYTES: usize = 1024 * 1024 * 1024;
const MAX_FILE_BYTES: usize = 512 * 1024 * 1024;
/// Consecutive movie frames one FFmpeg process streams before a new one is
/// opened. Long enough to amortise the process launch during playback, short
/// enough that a random seek never keeps a long-lived decoder alive.
const MOVIE_PLAYBACK_BATCH: usize = 16;

pub type CacheKey = (NodeId, i32, u32, u32);
/// A static-prefix snapshot. The string is a signature of every upstream node
/// plus the render format, so an edit automatically misses the old snapshot.
type CheckpointKey = (NodeId, String);

/// Display channel selectors shared by the CPU encoder, GPU preview and the
/// Viewer menus. `0` keeps the historical meaning (RGBA) so file proxies and
/// output encoders are unchanged; opaque RGB is a separate mode.
pub const DISPLAY_CHANNEL_RGBA: usize = 0;
pub const DISPLAY_CHANNEL_R: usize = 1;
pub const DISPLAY_CHANNEL_G: usize = 2;
pub const DISPLAY_CHANNEL_B: usize = 3;
pub const DISPLAY_CHANNEL_A: usize = 4;
pub const DISPLAY_CHANNEL_RGB: usize = 5;

// ---------------------------------------------------------------------------
// Image: linear float RGBA, premultiplied, bottom-left origin is irrelevant
// for the maths but we treat row 0 as the top row for display.
// ---------------------------------------------------------------------------

/// How linear scene values become display-encoded samples.
///
/// The gamma variant is Noda's original viewer path. The OCIO variant carries a
/// resolved transform chain from the composition's working space to a display
/// device and view, so the picture is decided by the config rather than by a
/// transfer function compiled into the binary.
#[derive(Clone, Debug)]
pub enum DisplayEncode {
    /// Linear → sRGB curve → `1/gamma` power.
    Gamma(f32),
    /// OpenColorIO display/view chain, applied to scene-linear RGB.
    Ocio(ocio::Processor),
}

/// How the RGB planes relate to alpha. Noda's compositing convention remains
/// premultiplied, but images may be explicitly marked straight (Natron's
/// `UnPreMultiplied` state) or opaque. The state travels with `Image` so the
/// Viewer, GPU preview, Premult/Unpremult nodes and writers can agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaState {
    /// RGB has already been multiplied by alpha. Merge expects this state.
    Premultiplied,
    /// RGB is straight / unassociated. Display and writers must not divide it
    /// by alpha, so `RGB > 0` with `A = 0` remains a visible colour.
    Straight,
    /// The image has no meaningful alpha; treat it as straight with `A = 1`.
    Opaque,
}

impl AlphaState {
    /// Stable index used by the GPU display shader.
    pub fn gpu_code(self) -> i32 {
        match self {
            AlphaState::Premultiplied => 0,
            AlphaState::Straight => 1,
            AlphaState::Opaque => 2,
        }
    }

    /// True when display should use RGB as stored instead of dividing by alpha.
    pub fn is_straight(self) -> bool {
        !matches!(self, AlphaState::Premultiplied)
    }

    /// Build from the shared `ALPHA_STATE_OPTIONS` index.
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => AlphaState::Straight,
            2 => AlphaState::Opaque,
            _ => AlphaState::Premultiplied,
        }
    }
}

/// Selector options shared by Channel Manager's output alpha state.
pub const ALPHA_STATE_OPTIONS: &[&str] = &["Premultiplied", "Straight", "Opaque"];

impl DisplayEncode {
    /// Transform one straight (un-premultiplied) linear RGB triple in place.
    #[inline]
    pub fn apply(&self, rgb: &mut [f32; 3]) {
        match self {
            DisplayEncode::Gamma(gamma) => {
                let g = gamma.max(0.01);
                for c in rgb.iter_mut() {
                    *c = linear_to_srgb(*c).powf(1.0 / g);
                }
            }
            DisplayEncode::Ocio(processor) => processor.apply(rgb),
        }
    }

    /// True when the chain actually changes values. Used to keep the viewer
    /// honest about whether colour management is doing anything.
    pub fn is_identity(&self) -> bool {
        match self {
            DisplayEncode::Gamma(g) => (*g - 1.0).abs() < 1e-6,
            DisplayEncode::Ocio(p) => p.is_identity(),
        }
    }
}

/// A rectangle in OpenEXR pixel coordinates. Origins may be negative and the
/// data window may extend beyond the display window, which is how cropped
/// plates, overscan and render regions are represented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageWindow {
    pub x: i32,
    pub y: i32,
    pub width: usize,
    pub height: usize,
}

impl ImageWindow {
    pub const fn new(x: i32, y: i32, width: usize, height: usize) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn is_valid(self) -> bool {
        self.width > 0 && self.height > 0
    }
}

/// The two independent EXR windows carried by an image. The pixel buffer is
/// the data window; the display window only defines where that buffer sits in
/// the full frame. Ordinary operators that allocate a new buffer drop this
/// metadata, while pass-through nodes and FileOut preserve it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageWindows {
    pub data: ImageWindow,
    pub display: ImageWindow,
}

#[derive(Clone, Debug)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 4]>,
    /// Auxiliary float channels carried from an EXR. Qualified names such as
    /// `beauty.R` let Channels Manager select a whole RGB layer instead of having
    /// FileIn extract one channel at a time. Ordinary operators regenerate
    /// this sidecar and keep only their RGBA pixels.
    pub channels: BTreeMap<String, Vec<f32>>,
    /// Alpha convention of the RGB planes. Defaults to premultiplied so every
    /// existing buffer keeps its historical interpretation.
    pub alpha_state: AlphaState,
    /// Optional EXR data/display window pair. `None` means the buffer is a
    /// full-frame image anchored at `(0, 0)`.
    pub windows: Option<ImageWindows>,
    /// Optional deep sample payload. `px` holds the front-to-back flattened
    /// premultiplied result so flat operators keep working unchanged; deep
    /// operators take this payload and produce a new deep image.
    pub deep: Option<Arc<deep::DeepFrame>>,
}

impl Image {
    pub fn new(w: usize, h: usize) -> Self {
        Image {
            w: w.max(1),
            h: h.max(1),
            px: vec![[0.0; 4]; w.max(1) * h.max(1)],
            channels: BTreeMap::new(),
            alpha_state: AlphaState::Premultiplied,
            windows: None,
            deep: None,
        }
    }

    pub fn filled(w: usize, h: usize, c: [f32; 4]) -> Self {
        let mut img = Image::new(w, h);
        img.px.fill(c);
        img
    }

    pub fn with_alpha_state(mut self, state: AlphaState) -> Self {
        self.alpha_state = state;
        self
    }

    /// Attach a deep sample payload, keeping the flattened `px` buffer in sync.
    pub fn with_deep(mut self, deep: deep::DeepFrame) -> Self {
        self.px = deep.flatten().px;
        self.windows = deep.windows;
        self.deep = Some(Arc::new(deep));
        self
    }

    /// Copy another image's alpha convention onto a freshly built result of
    /// the same size. Used by ops that allocate a new buffer.
    pub fn inherit_alpha_state(&mut self, source: &Image) {
        self.alpha_state = source.alpha_state;
    }

    /// Return an equivalent image whose RGB is premultiplied. Straight pixels
    /// are multiplied by alpha; opaque pixels are already compatible.
    pub fn as_premultiplied(&self) -> Image {
        let mut out = self.clone();
        if self.alpha_state == AlphaState::Straight {
            for p in &mut out.px {
                let a = p[3].clamp(0.0, 1.0);
                p[0] *= a;
                p[1] *= a;
                p[2] *= a;
            }
        }
        out.alpha_state = AlphaState::Premultiplied;
        out
    }

    /// Return an equivalent image whose RGB is straight. Premultiplied pixels
    /// are divided by alpha, with zero-alpha pixels falling back to zero.
    pub fn as_straight(&self) -> Image {
        let mut out = self.clone();
        if self.alpha_state == AlphaState::Premultiplied {
            for p in &mut out.px {
                let a = p[3].clamp(0.0, 1.0);
                if a > EPS {
                    p[0] /= a;
                    p[1] /= a;
                    p[2] /= a;
                } else {
                    p[0] = 0.0;
                    p[1] = 0.0;
                    p[2] = 0.0;
                }
            }
        }
        out.alpha_state = AlphaState::Straight;
        out
    }

    /// Return an equivalent image using `state` as its alpha convention. Unlike
    /// `as_premultiplied` / `as_straight`, this also supports `Opaque`, which
    /// behaves as straight colour with alpha forced to one.
    pub fn as_alpha_state(&self, state: AlphaState) -> Image {
        if self.alpha_state == state {
            return self.clone();
        }
        match state {
            AlphaState::Premultiplied => self.as_premultiplied(),
            AlphaState::Straight => self.as_straight(),
            AlphaState::Opaque => {
                let mut out = self.as_straight();
                for p in &mut out.px {
                    p[3] = 1.0;
                }
                out.alpha_state = AlphaState::Opaque;
                out
            }
        }
    }

    pub fn get_clamped(&self, x: isize, y: isize) -> [f32; 4] {
        let x = x.clamp(0, self.w as isize - 1) as usize;
        let y = y.clamp(0, self.h as isize - 1) as usize;
        self.px[y * self.w + x]
    }

    pub fn get_transparent(&self, x: isize, y: isize) -> [f32; 4] {
        if x < 0 || y < 0 || x >= self.w as isize || y >= self.h as isize {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            self.px[y as usize * self.w + x as usize]
        }
    }

    pub fn sample(&self, x: f32, y: f32, wrap: bool) -> [f32; 4] {
        if !x.is_finite() || !y.is_finite() {
            return [0.0; 4];
        }
        if wrap {
            let w = self.w as f32;
            let h = self.h as f32;
            return self.sample(x.rem_euclid(w), y.rem_euclid(h), false);
        }
        if x < -0.5 || y < -0.5 || x > self.w as f32 - 0.5 || y > self.h as f32 - 0.5 {
            return [0.0, 0.0, 0.0, 0.0];
        }
        let x0 = x.floor() as isize;
        let y0 = y.floor() as isize;
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let p00 = self.get_clamped(x0, y0);
        let p10 = self.get_clamped(x0 + 1, y0);
        let p01 = self.get_clamped(x0, y0 + 1);
        let p11 = self.get_clamped(x0 + 1, y0 + 1);
        let mut out = [0.0f32; 4];
        for c in 0..4 {
            let top = p00[c] + (p10[c] - p00[c]) * fx;
            let bot = p01[c] + (p11[c] - p01[c]) * fx;
            out[c] = top + (bot - top) * fy;
        }
        out
    }

    /// Convert to 8-bit display data. `exposure` is in stops (0 = neutral).
    /// `channel` uses the `DISPLAY_CHANNEL_*` constants: RGBA, R, G, B, A or
    /// opaque RGB. Straight and opaque images display their stored RGB; only
    /// premultiplied images are divided by alpha.
    ///
    /// This is the legacy gamma path; `to_rgba8_display` takes an explicit
    /// encoder so the viewer can hand over an OpenColorIO chain instead.
    pub fn to_rgba8(&self, exposure: f32, gamma: f32, channel: usize) -> Vec<u8> {
        self.to_rgba8_display(exposure, channel, &DisplayEncode::Gamma(gamma))
    }

    /// Convert to 8-bit display data through an explicit display encoder.
    ///
    /// Exposure is applied in linear light before the transform, which is what
    /// an exposure control means: a gain on scene values, not on code values.
    pub fn to_rgba8_display(
        &self,
        exposure: f32,
        channel: usize,
        encode: &DisplayEncode,
    ) -> Vec<u8> {
        let ev = 2f32.powf(exposure.clamp(-10.0, 10.0));
        let mut out = vec![0u8; self.w * self.h * 4];
        out.par_chunks_mut(4)
            .zip(self.px.par_iter())
            .for_each(|(o, p)| {
                let a = p[3].clamp(0.0, 1.0);
                let gain = if self.alpha_state.is_straight() {
                    ev
                } else if a > EPS {
                    ev / a
                } else {
                    0.0
                };
                let mut rgb = [
                    (p[0] * gain).max(0.0),
                    (p[1] * gain).max(0.0),
                    (p[2] * gain).max(0.0),
                ];
                encode.apply(&mut rgb);
                let out_a = if self.alpha_state == AlphaState::Opaque {
                    1.0
                } else {
                    a
                };
                let enc = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                match channel {
                    DISPLAY_CHANNEL_R => {
                        o[0] = enc(rgb[0]);
                        o[1] = o[0];
                        o[2] = o[0];
                        o[3] = 255;
                    }
                    DISPLAY_CHANNEL_G => {
                        o[0] = enc(rgb[1]);
                        o[1] = o[0];
                        o[2] = o[0];
                        o[3] = 255;
                    }
                    DISPLAY_CHANNEL_B => {
                        o[0] = enc(rgb[2]);
                        o[1] = o[0];
                        o[2] = o[0];
                        o[3] = 255;
                    }
                    DISPLAY_CHANNEL_A => {
                        let v = enc(out_a);
                        o[0] = v;
                        o[1] = v;
                        o[2] = v;
                        o[3] = 255;
                    }
                    DISPLAY_CHANNEL_RGB => {
                        o[0] = enc(rgb[0]);
                        o[1] = enc(rgb[1]);
                        o[2] = enc(rgb[2]);
                        o[3] = 255;
                    }
                    _ => {
                        // RGBA and any legacy caller using an out-of-range
                        // selector keep the original behaviour.
                        o[0] = enc(rgb[0]);
                        o[1] = enc(rgb[1]);
                        o[2] = enc(rgb[2]);
                        o[3] = enc(out_a);
                    }
                }
            });
        out
    }

    fn sample_plane(&self, plane: &[f32], x: f32, y: f32) -> f32 {
        if !x.is_finite() || !y.is_finite() {
            return 0.0;
        }
        let x0 = x.floor() as isize;
        let y0 = y.floor() as isize;
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let at = |ix: isize, iy: isize| {
            let ix = ix.clamp(0, self.w as isize - 1) as usize;
            let iy = iy.clamp(0, self.h as isize - 1) as usize;
            plane.get(iy * self.w + ix).copied().unwrap_or(0.0)
        };
        let top = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * fx;
        let bot = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * fx;
        top + (bot - top) * fy
    }

    pub fn resized(&self, w: usize, h: usize) -> Image {
        let w = w.max(1);
        let h = h.max(1);
        let mut out = Image::new(w, h);
        out.inherit_alpha_state(self);
        let sx = self.w as f32 / w as f32;
        let sy = self.h as f32 / h as f32;
        out.px
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                for x in 0..w {
                    row[x] = self.sample(
                        (x as f32 + 0.5) * sx - 0.5,
                        (y as f32 + 0.5) * sy - 0.5,
                        false,
                    );
                }
            });
        // Proxy renders must keep EXR sidecars too. Dropping them makes a
        // Channels Manager extraction silently fall back to the beauty plane
        // whenever the viewer renders through a reduced preview scale.
        out.channels = self
            .channels
            .par_iter()
            .map(|(name, plane)| {
                let mut resized = vec![0.0f32; w * h];
                for y in 0..h {
                    for x in 0..w {
                        resized[y * w + x] = self.sample_plane(
                            plane,
                            (x as f32 + 0.5) * sx - 0.5,
                            (y as f32 + 0.5) * sy - 0.5,
                        );
                    }
                }
                (name.clone(), resized)
            })
            .collect();
        out
    }

    pub fn pixel_at(&self, x: usize, y: usize) -> [f32; 4] {
        if x < self.w && y < self.h {
            self.px[y * self.w + x]
        } else {
            [0.0; 4]
        }
    }

    pub fn missing(w: usize, h: usize) -> Image {
        let mut img = Image::new(w, h);
        img.px
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                for x in 0..w {
                    let s = ((x / 24 + y / 24) % 2) as f32;
                    let base = 0.02 + s * 0.015;
                    let edge = x < 2 || y < 2 || x + 2 >= w || y + 2 >= h;
                    row[x] = if edge {
                        [0.35, 0.05, 0.28, 1.0]
                    } else {
                        [base, base * 1.1, base * 1.4, 1.0]
                    };
                }
            });
        img
    }
}

fn value_points(v: &Value) -> Vec<[f32; 2]> {
    match v {
        Value::Points(points) => points.iter().map(|p| p.pos).collect(),
        _ => Vec::new(),
    }
}

/// Guard against a corrupted or hand-edited project putting NaN/infinite
/// coordinates into a tracker key. Valid coordinates may sit outside the
/// image: a plane that slides partly out of shot keeps its off-frame keys.
fn sanitize_points(points: &[[f32; 2]]) -> Vec<[f32; 2]> {
    points
        .iter()
        .map(|p| tracking::clamp_track_position(*p))
        .collect()
}

fn set_points_key(g: &mut Graph, id: NodeId, frame: i32, points: &[[f32; 2]], interp: Interp) {
    set_points_key_with_confidence(g, id, frame, points, None, interp);
}

fn set_points_key_with_confidence(
    g: &mut Graph,
    id: NodeId,
    frame: i32,
    points: &[[f32; 2]],
    confidence: Option<&[f32]>,
    interp: Interp,
) {
    let key = frame as f32;
    let points = sanitize_points(points);
    let value = Value::Points(
        points
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut point = MaskPoint::new(*p, 0.0);
                point.track_confidence = confidence
                    .and_then(|values| values.get(i).copied())
                    .unwrap_or(1.0);
                point
            })
            .collect(),
    );
    if let Some(param) = g.node_mut(id).and_then(|n| n.param_mut("points")) {
        param.set_key(key, value, interp);
    }
}

fn points_from_value(value: Value) -> Vec<MaskPoint> {
    match value {
        Value::Points(points) => points,
        _ => Vec::new(),
    }
}

/// Install one tracker key produced by a background analysis. The UI uses
/// this to stream results into the visible graph before the worker's final
/// graph is installed. Existing confidence values are preserved so progress
/// updates never erase a score from an earlier analysis.
pub fn set_tracker_points_key(g: &mut Graph, id: NodeId, frame: i32, points: &[[f32; 2]]) -> bool {
    let Some(node) = g.node(id) else {
        return false;
    };
    let Some(param) = node.param("points") else {
        return false;
    };
    let interp = param
        .key_at(frame as f32)
        .map(|k| k.interp)
        .or_else(|| param.keys.first().map(|k| k.interp))
        .unwrap_or(Interp::Linear);
    let confidence: Vec<f32> = points_from_value(param.value_at(frame as f32))
        .into_iter()
        .map(|p| p.track_confidence)
        .collect();
    set_points_key_with_confidence(g, id, frame, points, Some(&confidence), interp);
    true
}

/// Read the measured points of a tracker at an exact project frame.
pub fn tracker_points_at(g: &Graph, id: NodeId, frame: i32) -> Vec<[f32; 2]> {
    let Some(param) = g.node(id).and_then(|n| n.param("points")) else {
        return Vec::new();
    };
    points_from_value(param.value_at(frame as f32))
        .into_iter()
        .map(|p| p.pos)
        .collect()
}

/// Replace a tracker's animated points with a static seed. Used on a cloned
/// graph for the round-trip check so expression-driven curves cannot override
/// the endpoint that the analysis just measured.
pub fn set_tracker_seed(g: &mut Graph, id: NodeId, frame: i32, points: &[[f32; 2]]) -> bool {
    let Some(param) = g.node_mut(id).and_then(|n| n.param_mut("points")) else {
        return false;
    };
    let points = sanitize_points(points);
    param.value = Value::Points(points.iter().map(|p| MaskPoint::new(*p, 0.0)).collect());
    param.keys.clear();
    param.expression = None;
    let _ = frame;
    true
}

/// Write final per-track confidence values into the frames an analysis
/// touched. Positions and interpolation are left exactly as analysed.
pub fn apply_track_confidence(
    g: &mut Graph,
    id: NodeId,
    frames: &[i32],
    confidence: &[f32],
) -> bool {
    let Some(node) = g.node(id) else {
        return false;
    };
    let Some(param) = node.param("points") else {
        return false;
    };
    let mut entries: Vec<(i32, Vec<[f32; 2]>, Interp)> = Vec::new();
    for frame in frames {
        let Some(key) = param.key_at(*frame as f32) else {
            continue;
        };
        let interp = key.interp;
        let positions = points_from_value(key.value.clone())
            .into_iter()
            .map(|p| p.pos)
            .collect();
        entries.push((*frame, positions, interp));
    }
    for (frame, positions, interp) in entries {
        set_points_key_with_confidence(g, id, frame, &positions, Some(confidence), interp);
    }
    true
}

#[derive(Clone)]
struct TrackerFileSource {
    id: NodeId,
    path: String,
    start_index: usize,
    count: usize,
    premult: bool,
    linear: bool,
}

/// Follow pass-through nodes to a movie FileIn that can be streamed straight
/// into tracker analysis. Anything more complex stays on the normal renderer.
fn tracker_file_source(
    g: &Graph,
    source: NodeId,
    fmt: &Format,
    from: i32,
    to: i32,
) -> Option<TrackerFileSource> {
    let mut id = source;
    let mut seen = HashSet::new();
    loop {
        if !seen.insert(id) {
            return None;
        }
        let node = g.node(id)?;
        if node.kind == NodeKind::FileIn {
            let path = node.t("path");
            if !video::is_video(&path) || !node.t("channel").trim().is_empty() {
                return None;
            }
            let from = from.clamp(fmt.start, fmt.end);
            let to = to.clamp(fmt.start, fmt.end);
            return Some(TrackerFileSource {
                id,
                path,
                start_index: (from - fmt.start).max(0) as usize,
                count: (to - from).unsigned_abs() as usize + 1,
                premult: node.b("premult"),
                linear: node.e("space") == 1,
            });
        }
        if matches!(
            node.kind,
            NodeKind::Null | NodeKind::Viewer | NodeKind::FileOut
        ) {
            id = *node.inputs.first()?.as_ref()?;
        } else {
            return None;
        }
    }
}

/// Read an animatable point parameter at an arbitrary frame. `Node::at_frame`
/// has already baked the current frame into `value`; this helper is for the
/// tracker's reference frame, which may be different.
fn points_at(n: &Node, key: &str, frame: f32) -> Vec<[f32; 2]> {
    n.param(key)
        .map(|p| value_points(&p.value_at(frame)))
        .unwrap_or_default()
}

/// How many tracker points exist at a frame. Rotation and scale need at least
/// two; the UI uses this to explain a translation-only export.
pub fn tracker_point_count(n: &Node, frame: f32) -> usize {
    points_at(n, "points", frame).len()
}

fn four_corners(points: &[[f32; 2]]) -> Option<[[f32; 2]; 4]> {
    if points.len() < 4 {
        return None;
    }
    Some([points[0], points[1], points[2], points[3]])
}

/// Normalised track positions converted to the pixel space the transform
/// models are solved in. Solving in pixels keeps rotation and scale honest on
/// non-square frames and makes the outlier tolerance a real pixel distance.
fn to_pixel_points(points: &[[f32; 2]], dim: [usize; 2]) -> Vec<[f32; 2]> {
    let sx = dim[0].saturating_sub(1).max(1) as f32;
    let sy = dim[1].saturating_sub(1).max(1) as f32;
    points.iter().map(|p| [p[0] * sx, p[1] * sy]).collect()
}

/// The four image corners after a pixel-space transform, back in normalised
/// coordinates so they can be handed to `ops::quad_warp`.
fn warped_corners(model: &tracking::TrackModel, dim: [usize; 2]) -> [[f32; 2]; 4] {
    let sx = dim[0].saturating_sub(1).max(1) as f32;
    let sy = dim[1].saturating_sub(1).max(1) as f32;
    [
        [0.0, 0.0],
        [1.0, 0.0],
        [1.0, 1.0],
        [0.0, 1.0],
    ]
    .map(|c| {
        let p = model.apply([c[0] * sx, c[1] * sy]);
        [p[0] / sx, p[1] / sy]
    })
}

/// Average a track's positions over a window of frames. This is the smoothed
/// path Natron's RemoveJitter and AddJitter motion types compare against.
fn smoothed_points(n: &Node, frame: f32, period: i32) -> Vec<[f32; 2]> {
    let center = points_at(n, "points", frame);
    if period <= 1 {
        return center;
    }
    let half = (period / 2).max(1);
    let mut acc = vec![[0.0f32; 2]; center.len()];
    let mut samples = 0usize;
    for offset in -half..=half {
        let pts = points_at(n, "points", frame + offset as f32);
        for (i, p) in pts.iter().enumerate() {
            if let Some(a) = acc.get_mut(i) {
                a[0] += p[0];
                a[1] += p[1];
            }
        }
        samples += 1;
    }
    if samples == 0 {
        return center;
    }
    for a in &mut acc {
        a[0] /= samples as f32;
        a[1] /= samples as f32;
    }
    acc
}

/// What a tracker node does to its own input at one frame.
///
/// The renderer turns this into pixels, and the viewer turns the same value
/// into a point map so the tracker overlay stays glued to the feature it is
/// tracking instead of drifting away from it in the warped output.
#[derive(Clone, Copy, Debug)]
enum TrackOutput {
    Identity,
    /// Translation in normalised image units.
    Shift([f32; 2]),
    /// Pixel-space model. The steady modes store it already inverted.
    Model(tracking::TrackModel),
}

/// Apply a 2D tracker's keyed motion paths to its input image.
///
/// `Path` and `Steady` are the plain translation pair they are named for.
/// `Affine` and `Affine Steady` fit the selected transform model over every
/// marker with outlier rejection, so one drifting track no longer bends the
/// result, and the image is resampled once instead of three times.
/// `Remove Jitter` maps the live path onto a smoothed copy of itself;
/// `Add Jitter` pushes it further along its own high-frequency deviation.
fn tracking2d_transform(img: &Image, n: &Node, frame: f32) -> Image {
    let dim = [img.w, img.h];
    match tracking2d_image_output(n, frame, dim) {
        TrackOutput::Identity => img.clone(),
        TrackOutput::Shift(d) => {
            ops::move2d(img, d[0] * img.w as f32, d[1] * img.h as f32, false)
        }
        TrackOutput::Model(model) => {
            let unit = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            ops::quad_warp(img, unit, warped_corners(&model, dim))
        }
    }
}

/// Raw reference -> current motion, independent of how the node chooses to
/// transform its own image. Roto's Track Paint needs this direction even when
/// the node is in Steady / Affine Steady mode.
fn tracking2d_motion_output(n: &Node, frame: f32, dim: [usize; 2]) -> TrackOutput {
    let current = points_at(n, "points", frame);
    let reference = points_at(n, "points", n.f("reference"));
    if current.is_empty() || reference.is_empty() {
        return TrackOutput::Identity;
    }
    let mode = n.e("mode");
    use tracking::motion;

    if matches!(mode, motion::PATH | motion::STEADY | motion::NONE) {
        let index = (n.i("track").max(0) as usize)
            .min(current.len() - 1)
            .min(reference.len() - 1);
        return TrackOutput::Shift([
            current[index][0] - reference[index][0],
            current[index][1] - reference[index][1],
        ]);
    }

    // Jitter modes compare the live path with a smoothed copy of itself. The
    // correspondences are current -> smoothed for removal, and current ->
    // current + deviation for addition, matching Natron's extraction.
    let (from_points, to_points) = match mode {
        motion::REMOVE_JITTER | motion::ADD_JITTER => {
            let smoothed = smoothed_points(n, frame, n.i("jitter"));
            let mut dst = Vec::with_capacity(current.len());
            for (c, s) in current.iter().zip(&smoothed) {
                if mode == motion::ADD_JITTER {
                    dst.push([2.0 * c[0] - s[0], 2.0 * c[1] - s[1]]);
                } else {
                    dst.push(*s);
                }
            }
            (current.clone(), dst)
        }
        _ => (reference.clone(), current.clone()),
    };

    let model = n.e("model");
    let Some(fit) = tracking::fit_track_model(
        &to_pixel_points(&from_points, dim),
        &to_pixel_points(&to_points, dim),
        dim,
        model,
    ) else {
        return active_track_shift(n, &reference, &current, false);
    };
    // A fit that most markers disagree with is not a description of the
    // motion, so trust it no further than a plain translation. Natron raises a
    // fitting-error warning in the same situation.
    if fit.total >= 4 && fit.inliers * 2 < fit.total {
        return active_track_shift(n, &reference, &current, false);
    }
    TrackOutput::Model(fit)
}

fn invert_track_output(out: TrackOutput) -> TrackOutput {
    match out {
        TrackOutput::Identity => TrackOutput::Identity,
        TrackOutput::Shift(d) => TrackOutput::Shift([-d[0], -d[1]]),
        TrackOutput::Model(model) => match tracking::invert_homography(&model.matrix) {
            Some(matrix) => TrackOutput::Model(tracking::TrackModel {
                matrix,
                inliers: model.inliers,
                total: model.total,
            }),
            None => TrackOutput::Identity,
        },
    }
}

/// The transform a 2D tracker applies to its own image. Steady modes run the
/// raw motion backwards; `None` keeps the tracks but leaves the pixels alone.
fn tracking2d_image_output(n: &Node, frame: f32, dim: [usize; 2]) -> TrackOutput {
    use tracking::motion;
    let mode = n.e("mode");
    if mode == motion::NONE {
        return TrackOutput::Identity;
    }
    let raw = tracking2d_motion_output(n, frame, dim);
    if matches!(mode, motion::STEADY | motion::AFFINE_STEADY) {
        invert_track_output(raw)
    } else {
        raw
    }
}

fn track_output_to_map(out: TrackOutput, dim: [usize; 2]) -> Option<TrackPointMap> {
    match out {
        TrackOutput::Identity => None,
        TrackOutput::Shift(d) => Some(TrackPointMap::translation(d)),
        TrackOutput::Model(model) => Some(TrackPointMap::from_pixel(model.matrix, dim)),
    }
}

/// Fallback used when a transform cannot be solved: move the image by the
/// active track's own displacement.
fn active_track_shift(
    n: &Node,
    reference: &[[f32; 2]],
    current: &[[f32; 2]],
    steady: bool,
) -> TrackOutput {
    let index = (n.i("track").max(0) as usize)
        .min(current.len().saturating_sub(1))
        .min(reference.len().saturating_sub(1));
    let sign = if steady { -1.0 } else { 1.0 };
    TrackOutput::Shift([
        sign * (current[index][0] - reference[index][0]),
        sign * (current[index][1] - reference[index][1]),
    ])
}

/// A 2D point map in normalised image space.
///
/// The renderer warps pixels with it and the viewer places the tracker overlay
/// with it, so the boxes and the motion path are drawn in the space of the
/// image actually on screen instead of the node's untouched input.
#[derive(Clone, Copy, Debug)]
pub struct TrackPointMap {
    m: [[f64; 3]; 3],
}

impl TrackPointMap {
    pub(crate) fn translation(d: [f32; 2]) -> Self {
        Self {
            m: [
                [1.0, 0.0, d[0] as f64],
                [0.0, 1.0, d[1] as f64],
                [0.0, 0.0, 1.0],
            ],
        }
    }

    /// Re-express a pixel-space model in normalised coordinates.
    fn from_pixel(m: [[f64; 3]; 3], dim: [usize; 2]) -> Self {
        let sx = dim[0].saturating_sub(1).max(1) as f64;
        let sy = dim[1].saturating_sub(1).max(1) as f64;
        // S^-1 * M * S with S = diag(sx, sy, 1).
        Self {
            m: [
                [m[0][0], m[0][1] * sy / sx, m[0][2] / sx],
                [m[1][0] * sx / sy, m[1][1], m[1][2] / sy],
                [m[2][0] * sx, m[2][1] * sy, m[2][2]],
            ],
        }
    }

    pub fn apply(&self, p: [f32; 2]) -> [f32; 2] {
        tracking::apply_homography(&self.m, p)
    }

    pub fn inverse(&self) -> Option<Self> {
        tracking::invert_homography(&self.m).map(|m| Self { m })
    }

    /// True when the map leaves every point where it is.
    pub fn is_identity(&self) -> bool {
        (0..3).all(|r| (0..3).all(|c| {
            let want = if r == c { 1.0 } else { 0.0 };
            (self.m[r][c] - want).abs() < 1e-9
        }))
    }
}

/// The transform a tracker node applies to its own input at `frame`.
///
/// This is the image-space map: Steady / Stabilize are reversed, and
/// `Track Only` / `None` pass the image through. The viewer uses it so its
/// overlay stays glued to the picture on screen.
pub fn tracker_output_map(n: &Node, frame: f32, dim: [usize; 2]) -> Option<TrackPointMap> {
    let map = match n.kind {
        NodeKind::Tracking2D => {
            track_output_to_map(tracking2d_image_output(n, frame, dim), dim)?
        }
        NodeKind::PlanarTracker => planar_tracker_image_map(n, frame)?,
        _ => return None,
    };
    if map.is_identity() {
        None
    } else {
        Some(map)
    }
}

/// The reference -> current motion carried by the tracker, regardless of how
/// its own image is transformed. Roto's Track Paint uses this so a shape drawn
/// on the reference frame follows the surface even in Steady, Stabilize or
/// Track Only mode.
pub fn tracker_motion_map(n: &Node, frame: f32, dim: [usize; 2]) -> Option<TrackPointMap> {
    let map = match n.kind {
        NodeKind::Tracking2D => {
            track_output_to_map(tracking2d_motion_output(n, frame, dim), dim)?
        }
        NodeKind::PlanarTracker => planar_tracker_motion_map(n, frame)?,
        _ => return None,
    };
    if map.is_identity() {
        None
    } else {
        Some(map)
    }
}

fn translation_matrix(dx: f64, dy: f64) -> [[f64; 3]; 3] {
    [[1.0, 0.0, dx], [0.0, 1.0, dy], [0.0, 0.0, 1.0]]
}

/// Split the linear part of a 2D transform into the scale and rotation
/// channels Transform exposes. An affine shear or a perspective term cannot be
/// represented by those channels; its best affine approximation is used instead.
fn decompose_linear(h: &[[f64; 3]; 3]) -> (f64, f64, f64) {
    let sx = h[0][0].hypot(h[1][0]).max(1e-6);
    let angle = h[1][0].atan2(h[0][0]);
    let (sin, cos) = angle.sin_cos();
    let sy = (-sin * h[0][1] + cos * h[1][1]).abs().max(1e-6);
    (angle.to_degrees(), sx, sy)
}

/// Extract the tracker's keyed motion as Transform channels. Matchmove keys
/// follow the reference frame; Stabilize keys apply the inverse. Both are
/// decomposed about the reference markers' centroid so scale and rotation
/// stay anchored to the feature rather than to the image centre.
pub fn track_transform(
    n: &Node,
    fmt: &Format,
    kind: TrackExportKind,
) -> Result<TrackTransform, String> {
    if !matches!(n.kind, NodeKind::Tracking2D | NodeKind::PlanarTracker) {
        return Err("select a tracker node first".into());
    }
    let Some(param) = n.param("points") else {
        return Err("tracker has no points".into());
    };
    let (first, last) = if param.keys.is_empty() {
        (fmt.start, fmt.end)
    } else {
        let frames: Vec<i32> = param.keys.iter().map(|k| k.frame.round() as i32).collect();
        (
            *frames.iter().min().unwrap_or(&fmt.start),
            *frames.iter().max().unwrap_or(&fmt.end),
        )
    };
    if last < first {
        return Err("the track has no frames to export".into());
    }
    let reference = n.f("reference").round() as i32;
    let reference_points = points_at(n, "points", reference as f32);
    if reference_points.is_empty() {
        return Err("add at least one track point before exporting".into());
    }
    let dim = [fmt.width.max(1) as usize, fmt.height.max(1) as usize];
    // A planar tracker always solves a homography over its four corners;
    // Tracking 2D uses the transform model chosen in its parameters.
    let model = if n.kind == NodeKind::PlanarTracker {
        5
    } else {
        n.e("model")
    };
    let reference_px = to_pixel_points(&reference_points, dim);
    let count = reference_px.len().max(1) as f64;
    let pivot = [
        reference_px.iter().map(|p| p[0] as f64).sum::<f64>() / count,
        reference_px.iter().map(|p| p[1] as f64).sum::<f64>() / count,
    ];
    let mut keys = Vec::with_capacity((last - first + 1).max(0) as usize);
    for frame in first..=last {
        let mut current = points_at(n, "points", frame as f32);
        while current.len() < reference_points.len() {
            current.push(reference_points[current.len()]);
        }
        let current_px = to_pixel_points(&current[..reference_points.len()], dim);
        let fit = tracking::fit_track_model(&reference_px, &current_px, dim, model);
        let now = [
            current_px.iter().map(|p| p[0] as f64).sum::<f64>() / count,
            current_px.iter().map(|p| p[1] as f64).sum::<f64>() / count,
        ];
        let matrix = match fit {
            Some(fit) => fit.matrix,
            None => translation_matrix(now[0] - pivot[0], now[1] - pivot[1]),
        };
        let matrix = match kind {
            TrackExportKind::MatchMove => matrix,
            TrackExportKind::Stabilize => tracking::invert_homography(&matrix)
                .unwrap_or_else(|| translation_matrix(pivot[0] - now[0], pivot[1] - now[1])),
        };
        let norm = if matrix[2][2].abs() > 1e-9 {
            matrix[2][2]
        } else {
            1.0
        };
        let h = [
            [matrix[0][0] / norm, matrix[0][1] / norm, matrix[0][2] / norm],
            [matrix[1][0] / norm, matrix[1][1] / norm, matrix[1][2] / norm],
            [matrix[2][0] / norm, matrix[2][1] / norm, 1.0],
        ];
        let (angle, scale_x, scale_y) = decompose_linear(&h);
        // With the pivot fixed at the reference centroid, the fitted output
        // p' = A*p + b becomes Transform's t = b + A*pivot - pivot.
        let x = h[0][2] + h[0][0] * pivot[0] + h[0][1] * pivot[1] - pivot[0];
        let y = h[1][2] + h[1][0] * pivot[0] + h[1][1] * pivot[1] - pivot[1];
        keys.push(TrackTransformKey {
            frame,
            x: x as f32,
            y: y as f32,
            angle: angle as f32,
            scale_x: (scale_x as f32).clamp(0.01, 8.0),
            scale_y: (scale_y as f32).clamp(0.01, 8.0),
        });
    }
    Ok(TrackTransform {
        keys,
        pivot: [
            (pivot[0] / dim[0].saturating_sub(1).max(1) as f64) as f32,
            (pivot[1] / dim[1].saturating_sub(1).max(1) as f64) as f32,
        ],
    })
}

/// Write a tracked transform into a Transform node as linear keys.
pub fn apply_track_transform(node: &mut Node, transform: &TrackTransform) {
    for key in &transform.keys {
        for (param, value) in [
            ("x", key.x),
            ("y", key.y),
            ("angle", key.angle),
            ("scale_x", key.scale_x),
            ("scale_y", key.scale_y),
        ] {
            if let Some(p) = node.param_mut(param) {
                p.set_key(key.frame as f32, Value::Float(value), Interp::Linear);
            }
        }
    }
    for (param, value) in [
        ("center_x", transform.pivot[0]),
        ("center_y", transform.pivot[1]),
    ] {
        if let Some(p) = node.param_mut(param) {
            p.value = Value::Float(value);
        }
    }
}

/// The planar tracker's raw reference -> current homography. This is the
/// motion a painted shape must follow, whatever the node's image Output mode.
fn planar_tracker_motion_map(n: &Node, frame: f32) -> Option<TrackPointMap> {
    let current = points_at(n, "points", frame);
    let reference = points_at(n, "points", n.f("reference"));
    let (cur, reference) = (four_corners(&current)?, four_corners(&reference)?);
    Some(TrackPointMap {
        m: ops::quad_homography(&reference, &cur),
    })
}

/// How a planar tracker transforms its own image. `Track Only` deliberately
/// returns `None`: the corners still carry a homography for Roto and Transform
/// exports, but the pixels are left alone.
fn planar_tracker_image_map(n: &Node, frame: f32) -> Option<TrackPointMap> {
    use tracking::planar_mode;
    match n.e("mode") {
        planar_mode::CORNER_PIN | planar_mode::TRANSLATE => planar_tracker_motion_map(n, frame),
        planar_mode::STABILIZE => planar_tracker_motion_map(n, frame)?.inverse(),
        _ => None,
    }
}

/// Resolve the tracker used by Roto's Track Paint. An explicit `track_node`
/// name still wins; `track_auto` falls back to the first 2D/planar tracker in
/// the graph so a painter does not have to type a node name by hand.
fn roto_tracker_node<'a>(g: &'a Graph, base: &Node) -> Option<&'a Node> {
    let name = base.t("track_node");
    let mut fallback = None;
    for t in &g.nodes {
        if !matches!(t.kind, NodeKind::Tracking2D | NodeKind::PlanarTracker) {
            continue;
        }
        if t.name == name {
            return Some(t);
        }
        if fallback.is_none() {
            fallback = Some(t);
        }
    }
    if base.b("track_auto") {
        fallback
    } else {
        None
    }
}

/// Find the outer `Transform3D` rig feeding a camera, if any. Compiling from
/// that root preserves the rig transform in `Camera::world()`.
fn camera_branch_root(g: &Graph, mut id: NodeId) -> NodeId {
    let mut seen = HashSet::new();
    while seen.insert(id) {
        let parent = g.nodes.iter().find(|n| {
            n.kind == NodeKind::Transform3D && n.inputs.iter().flatten().any(|input| *input == id)
        });
        match parent {
            Some(n) => id = n.id,
            None => break,
        }
    }
    id
}

fn first_camera_in_branch(g: &Graph, root: NodeId) -> Option<NodeId> {
    let mut stack = vec![root];
    let mut seen = HashSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let n = g.node(id)?;
        if n.kind == NodeKind::Camera3D {
            return Some(id);
        }
        stack.extend(n.inputs.iter().flatten().copied());
    }
    None
}

fn named_camera_node(g: &Graph, name: &str) -> Option<NodeId> {
    if name.is_empty() {
        return None;
    }
    g.nodes
        .iter()
        .find(|n| n.kind == NodeKind::Camera3D && n.name == name)
        .map(|n| n.id)
}

/// Resolve the camera used by Relight3D. A wired Camera input wins; a typed
/// Camera Node overrides it; Auto Camera falls back to the first Camera3D in
/// the graph. Missing cameras return the compositor default with a warning so
/// the node still produces a usable image.
fn relight3d_camera(
    g: &Graph,
    n: &Node,
    frame: i32,
    fmt: &Format,
) -> (scene::Camera, Option<String>) {
    let eg = crate::script::eval_graph(g, fmt, frame as f32);
    let wired = n.inputs.get(1).copied().flatten();
    let mut scene_root = None;
    let mut camera_root = None;
    let mut preferred = None;

    if let Some(root) = wired {
        match eg.node(root).map(|node| node.kind) {
            Some(NodeKind::Camera3D) => {
                preferred = Some(root);
                camera_root = Some(camera_branch_root(&eg, root));
            }
            Some(_) => {
                scene_root = Some(root);
                preferred = scene::scene_camera(&eg, Some(root))
                    .or_else(|| first_camera_in_branch(&eg, root));
                camera_root = preferred.map(|id| camera_branch_root(&eg, id));
            }
            None => {}
        }
    }

    let named = if n.b("auto_camera") {
        None
    } else {
        named_camera_node(&eg, &n.t("camera_node"))
    };
    if let Some(id) = named {
        if eg.node(id).map(|node| node.kind) == Some(NodeKind::Camera3D) {
            preferred = Some(id);
            camera_root = Some(camera_branch_root(&eg, id));
        }
    } else if preferred.is_none() && n.b("auto_camera") {
        preferred = eg
            .nodes
            .iter()
            .find(|node| node.kind == NodeKind::Camera3D)
            .map(|node| node.id);
        camera_root = preferred.map(|id| camera_branch_root(&eg, id));
    }

    let aspect = fmt.width as f32 / fmt.height.max(1) as f32;
    let plan = scene::compile_with_aspect(&eg, scene_root, camera_root, Some(aspect));
    if let Some(camera) = plan.active_camera(preferred) {
        return (camera.camera, None);
    }
    if let Some(id) = preferred.or(wired) {
        if let Some(node) = eg.node(id) {
            if node.kind == NodeKind::Camera3D {
                return (scene::camera_from_node(node), None);
            }
        }
    }
    (
        scene::Camera::default(),
        Some("no Camera3D in the scene; using the default camera".to_string()),
    )
}

/// Apply a planar tracker's homography (or its inverse) to its input image.
fn planar_tracker_transform(img: &Image, n: &Node, frame: f32) -> Image {
    match planar_tracker_image_map(n, frame) {
        Some(map) => ops::warp_homography(img, &map.m),
        None => img.clone(),
    }
}

fn image_bytes(img: &Image) -> usize {
    let pixels = img.px.len() * std::mem::size_of::<[f32; 4]>();
    // Sidecar EXR layers are as large as the image again for every channel,
    // and a multi-layer plate carries a dozen of them. Counting only `px` let
    // the cache hold several gigabytes while it believed it was inside a
    // 256 MB budget, which is how a session grew until the process died.
    let channels: usize = img
        .channels
        .values()
        .map(|plane| plane.len() * std::mem::size_of::<f32>())
        .sum();
    let deep: usize = img
        .deep
        .as_ref()
        .map(|d| {
            let samples = d.sample_total();
            samples * (std::mem::size_of::<f32>() * 4 + std::mem::size_of::<[f32; 4]>())
                + d.aovs.len() * samples * std::mem::size_of::<f32>()
        })
        .unwrap_or(0);
    pixels + channels + deep
}

/// Read the selected mask channel and apply the node's invert toggle.
fn mask_value(px: [f32; 4], channel: usize, invert: bool) -> f32 {
    let value = match channel {
        1 => px[0],
        2 => px[1],
        3 => px[2],
        4 => 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2],
        _ => px[3],
    }
    .clamp(0.0, 1.0);
    if invert {
        1.0 - value
    } else {
        value
    }
}

/// Combine a node's result with its Mask input. `Multiply` keeps the old
/// behaviour; `Add` and `Subtract` make chained mattes behave like unions and
/// differences.
fn combine_mask(
    before: [f32; 4],
    after: [f32; 4],
    k: f32,
    mode: usize,
) -> [f32; 4] {
    match mode {
        1 => {
            let mut out = [0.0; 4];
            for c in 0..4 {
                out[c] = (after[c] + k).clamp(0.0, 1.0);
            }
            out
        }
        2 => {
            let mut out = [0.0; 4];
            for c in 0..4 {
                out[c] = (after[c] - k).clamp(0.0, 1.0);
            }
            out
        }
        _ => ops::lerp4(before, after, k),
    }
}

/// Produce a white matte from a mask image using the node's channel/invert
/// controls. Used for OFX nodes that expose a real Mask clip.
fn shaped_mask(mask: &Image, channel: usize, invert: bool) -> Image {
    let mut out = Image::new(mask.w, mask.h);
    out.px
        .par_iter_mut()
        .zip(mask.px.par_iter())
        .for_each(|(dst, src)| {
            let k = mask_value(*src, channel, invert);
            *dst = [k, k, k, k];
        });
    out
}

/// Post-process a decoded Cryptomatte matte while keeping it premultiplied.
fn shape_matte(img: &mut Image, gain: f32, threshold: f32, invert: bool) {
    let threshold = threshold.clamp(0.0, 0.999);
    let gain = gain.max(0.0);
    img.px.par_iter_mut().for_each(|p| {
        let mut a = p[3].clamp(0.0, 1.0);
        if threshold > 0.0 {
            a = ((a - threshold) / (1.0 - threshold)).clamp(0.0, 1.0);
        }
        a = (a * gain).clamp(0.0, 1.0);
        if invert {
            a = 1.0 - a;
        }
        *p = [a, a, a, a];
    });
}

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Every tile a ContactSheet node will render at `frame`, in sheet order.
///
/// The renderer and the viewer's incremental build share this so both agree
/// on tile count, frame numbers and labels; a tile that fails to render is
/// skipped by both in exactly the same place.
pub fn contact_sheet_tiles(n: &Node, frame: i32, g: &Graph) -> Vec<(NodeId, i32, String)> {
    let range = n.v2("frame_range");
    let offset = range[0].round() as i32;
    let last_offset = range[1].round() as i32;
    let (first_offset, last_offset) = if offset <= last_offset {
        (offset, last_offset)
    } else {
        (last_offset, offset)
    };
    let first_frame = if n.b("absolute") {
        first_offset
    } else {
        frame + first_offset
    };
    let last_frame = if n.b("absolute") {
        last_offset
    } else {
        frame + last_offset
    };
    let multi_frame = last_frame > first_frame;
    let mut out = Vec::new();
    for id in n.inputs.iter().copied().flatten() {
        // Generated AOV managers are named after their EXR layer; the source
        // clip itself is the RGBA beauty tile.
        let name = g
            .node(id)
            .map(|node| {
                if node.kind == NodeKind::FileIn {
                    "RGBA".to_string()
                } else {
                    node.name.clone()
                }
            })
            .unwrap_or_default();
        for f in first_frame..=last_frame {
            out.push((
                id,
                f,
                if multi_frame {
                    format!("{name} · {f}")
                } else {
                    name.clone()
                },
            ));
        }
    }
    out
}

/// Lay out already-rendered ContactSheet tiles with the node's current grid.
pub fn contact_sheet_finish(n: &Node, tiles: &[Image], labels: &[String]) -> Image {
    let resolution = n.v2("resolution");
    let grid = n.v2("rows_columns");
    ops::contact_sheet_with_labels(
        tiles,
        resolution[0].round().max(1.0) as usize,
        resolution[1].round().max(1.0) as usize,
        grid[0].round().max(1.0) as usize,
        grid[1].round().max(1.0) as usize,
        n.i("gap").max(0) as usize,
        n.b("center"),
        n.e("row_order"),
        n.e("col_order"),
        labels,
    )
}

// ---------------------------------------------------------------------------
// Renderer
// ---------------------------------------------------------------------------

pub struct Renderer {
    cache: HashMap<CacheKey, Arc<Image>>,
    cache_order: VecDeque<CacheKey>,
    cache_bytes: usize,
    cache_limit: usize,
    /// Frame-independent snapshots taken at Reformat/Merge boundaries. A static
    /// prefix is rendered once and reused on later frames until an upstream
    /// node changes, so scrubbing does not rebuild a nearly finished comp.
    checkpoints: HashMap<CheckpointKey, Arc<Image>>,
    checkpoint_order: VecDeque<CheckpointKey>,
    checkpoint_bytes: usize,
    checkpoint_limit: usize,
    files: HashMap<String, Arc<Image>>,
    /// Native dimensions of decoded files, kept even when an interaction
    /// preview was decoded smaller so the UI can report the real frame size.
    source_sizes: HashMap<String, (usize, usize)>,
    files_order: VecDeque<String>,
    files_bytes: usize,
    file_limit: usize,
    exr_channels: HashMap<String, Vec<String>>,
    crypto_sets: HashMap<String, Vec<CryptomatteSet>>,
    video_info: HashMap<String, video::VideoInfo>,
    /// Depth Anything session and scrubbing cache for the DepthMap node. The
    /// model and ONNX Runtime are supplied by the artist, never bundled.
    depth: depth_map::DepthEngine,
    /// Set only while tracker analysis is rendering its source branch. FileIn
    /// then decodes movies/stills straight to this proxy size instead of
    /// loading full-resolution pixels that are resized a moment later.
    analysis_target: Option<(usize, usize)>,
    /// Intrinsic size of the last FileIn decoded for analysis, before resizing.
    analysis_source_dim: Option<(usize, usize)>,
    /// One FFmpeg process streams the whole analysis range for a movie FileIn.
    analysis_stream: Option<video::FrameStream>,
    analysis_stream_node: Option<NodeId>,
    /// Sequential playback stream for the current movie FileIn. The key is
    /// path + colour flags, so two nodes reading the same clip with different
    /// settings never share a decoder. Frames still land in `files`, which is
    /// what makes scrubbing backwards cheap.
    movie_stream: Option<(String, video::FrameStream)>,
    /// Frames the last analysis could not measure and held or guessed.
    track_held: usize,
    visiting: HashSet<NodeId>,
    /// Canonical paths of Precomp projects currently on the render stack.
    /// Prevents an external project from referring back to itself.
    precomp_stack: Vec<String>,
    /// Images injected into a child `.custools` graph by the parent instance.
    /// Keyed by internal node id and input slot.
    custool_inputs: HashMap<(NodeId, usize), Arc<Image>>,
    /// Resolution ratio of the current render. Preview renders are smaller,
    /// so pixel-sized parameters are scaled to keep the image looking the same
    /// as the full-resolution result that follows a moment later.
    preview_scale: f32,
    /// Optional interaction cap for decoded stills. The app sets this so an
    /// 8K plate is decoded at viewport resolution during edits; export and
    /// headless renderers leave it unset and keep full source quality.
    file_decode_limit: Option<usize>,
    /// Config used by `ColorSpace` nodes in OCIO mode. `None` means the node
    /// has no config and passes its image through unchanged.
    ocio_config: Option<Arc<ocio::Config>>,
    /// Resolved colour-space pairs for `ColorSpace` nodes.
    ocio_cache: HashMap<(String, String), Result<Arc<ocio::Processor>, String>>,
    /// Lazily created native GPU scene backend. `None` is valid on machines
    /// without a `wgpu` adapter; the CPU rasteriser stays the reference.
    gpu_scene: Option<scene::GpuRenderer>,
    gpu_scene_tried: bool,
    /// Bounded, frame-addressed cache of decoded OpenVDB volumes.
    volumes: scene::VolumeCache,
    /// Snapshot cache for the clean-room CPU particle backend. Cleared when
    /// the emitter config changes so a slider edit cannot reuse old state.
    particle_cpu: scene::particle_system::CpuSimulator,
    particle_config: Option<scene::particle_system::EmitterConfig>,
    /// Reference-frame mattes for WizaM temporal propagation. The key
    /// includes the stroke table and segmentation knobs so an edit always
    /// invalidates the cached matte for that reference frame.
    roto_brush_cache: HashMap<(NodeId, i32, String), Arc<Image>>,
    roto_brush_cache_order: VecDeque<(NodeId, i32, String)>,
    pub log: Vec<String>,
    /// Most recent expression failure, surfaced in the status bar once per
    /// rebuild. The full history stays in `log` for headless diagnostics.
    last_expression_error: Option<String>,
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

/// True when an operator's result keeps the alpha convention of its primary
/// input. This is the Natron-style state propagation that lets a Straight
/// image from Channels Manager survive downstream Blur, Transform, Grade and
/// similar tools without every operator having to rebuild its own treatment.
///
/// Sources, keyers, compositing nodes and explicit conversion nodes are
/// excluded because they define their own state. The renderer still lets each
/// operator keep its own metadata when it has deliberately changed the state.
fn inherits_primary_input_alpha_state(kind: NodeKind) -> bool {
    if kind.is_source() {
        return false;
    }
    !matches!(
        kind,
        NodeKind::FileOut
            | NodeKind::DrawMask
            | NodeKind::Roto
            | NodeKind::RotoBrush
            | NodeKind::Text
            | NodeKind::LumaKey
            | NodeKind::ChromaKey
            | NodeKind::DiffKey
            | NodeKind::Speck
            | NodeKind::SpeckColor
            | NodeKind::Cryptomatte
            | NodeKind::Merge
            | NodeKind::MultiMerge
            | NodeKind::KeyMix
            | NodeKind::ZCompose
            | NodeKind::Lightwrap
            | NodeKind::Premult
            | NodeKind::Unpremult
            | NodeKind::ChannelsManager
            | NodeKind::Switch
            | NodeKind::ContactSheet
            | NodeKind::Precomp
            | NodeKind::DepthMap
            | NodeKind::NormalMap
            | NodeKind::Relight2D
            | NodeKind::Custools
            | NodeKind::Ofx
            | NodeKind::Camera3D
            | NodeKind::CameraTracker3D
            | NodeKind::Projector3D
            | NodeKind::Light3D
            | NodeKind::Card3D
            | NodeKind::Scene3D
            | NodeKind::Transform3D
            | NodeKind::Model3D
            | NodeKind::Material3D
            | NodeKind::Text3D
            | NodeKind::Particle3D
            | NodeKind::VdbIn
            | NodeKind::ScanlineRender
            | NodeKind::RaytraceRender
            | NodeKind::Relight3D
            | NodeKind::Backdrop
    )
}

/// Input used as the "before" image for Strength and Mask blending. Most
/// two-image tools blend against their background, but Defocus's second image
/// input is a depth pass and must never become the visual baseline.
fn effect_baseline_slot(n: &Node) -> usize {
    // Defocus's second input is depth; Roto's second input is its mask;
    // Relight3D's second input is a 3D camera. All must blend Strength against
    // the first (visual) input.
    if matches!(
        n.kind,
        NodeKind::Defocus
        | NodeKind::Roto
        | NodeKind::RotoBrush
        | NodeKind::MultiMerge
        | NodeKind::Relight3D
    ) {
        // MultiMerge slot 1 is FG0 and slot 2 is its matte. Strength must
        // always blend against BG, never against a paired matte socket.
        0
    } else if n.kind.image_input_count() >= 2 {
        1
    } else {
        0
    }
}

/// A Retime point becomes Bezier only after it has explicit handle offsets.
/// Legacy Warp curves carry zero offsets on every point and must stay linear.
pub fn retime_point_is_bezier(point: &MaskPoint) -> bool {
    point.smooth && (point.in_handle != [0.0, 0.0] || point.out_handle != [0.0, 0.0])
}

fn retime_sorted_points(points: &[MaskPoint]) -> Vec<MaskPoint> {
    let mut curve = points.to_vec();
    curve.sort_by(|a, b| {
        a.pos[0]
            .partial_cmp(&b.pos[0])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    curve
}

/// Cubic Bezier control points for one Warp segment, in normalized time space.
/// Only endpoints that the artist promoted to Bezier contribute handles.
fn retime_segment_controls(curve: &[MaskPoint], index: usize) -> [[f32; 2]; 4] {
    let a = &curve[index];
    let b = &curve[index + 1];
    let prev = if index > 0 { curve[index - 1].pos } else { a.pos };
    let next_b = if index + 2 < curve.len() {
        curve[index + 2].pos
    } else {
        b.pos
    };
    let out = if retime_point_is_bezier(a) {
        a.effective_handles(prev, b.pos).1
    } else {
        [0.0, 0.0]
    };
    let incoming = if retime_point_is_bezier(b) {
        b.effective_handles(a.pos, next_b).0
    } else {
        [0.0, 0.0]
    };
    [
        a.pos,
        [a.pos[0] + out[0], a.pos[1] + out[1]],
        [b.pos[0] + incoming[0], b.pos[1] + incoming[1]],
        b.pos,
    ]
}

fn retime_cubic(seg: &[[f32; 2]; 4], u: f32) -> [f32; 2] {
    let v = 1.0 - u;
    let a = v * v * v;
    let b = 3.0 * v * v * u;
    let c = 3.0 * v * u * u;
    let d = u * u * u;
    [
        seg[0][0] * a + seg[1][0] * b + seg[2][0] * c + seg[3][0] * d,
        seg[0][1] * a + seg[1][1] * b + seg[2][1] * c + seg[3][1] * d,
    ]
}

/// Invert the curve's X coordinate. A coarse scan finds the right branch if a
/// hand-dragged handle made X non-monotonic, then bisection refines it.
fn retime_bezier_u(seg: &[[f32; 2]; 4], x: f32) -> f32 {
    let mut best_u = 0.0;
    let mut best_error = f32::MAX;
    for i in 0..=32 {
        let u = i as f32 / 32.0;
        let error = (retime_cubic(seg, u)[0] - x).abs();
        if error < best_error {
            best_error = error;
            best_u = u;
        }
    }
    let step = 1.0 / 32.0;
    let mut lo = (best_u - step).max(0.0);
    let mut hi = (best_u + step).min(1.0);
    for _ in 0..18 {
        let mid = (lo + hi) * 0.5;
        if retime_cubic(seg, mid)[0] < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) * 0.5
}

/// Interpolate Retime's normalized Warp curve. Legacy zero-handle points stay
/// linear; promoted Bezier points use the same cubic model as Roto splines.
pub fn retime_warp_value(points: &[MaskPoint], t: f32) -> f32 {
    if points.is_empty() {
        return t;
    }
    let curve = retime_sorted_points(points);
    let t = t.clamp(0.0, 1.0);
    if t <= curve[0].pos[0] {
        return curve[0].pos[1];
    }
    if t >= curve[curve.len() - 1].pos[0] {
        return curve[curve.len() - 1].pos[1];
    }
    for (i, pair) in curve.windows(2).enumerate() {
        if t >= pair[0].pos[0] && t <= pair[1].pos[0] {
            let span = (pair[1].pos[0] - pair[0].pos[0]).max(1.0e-6);
            if !retime_point_is_bezier(&pair[0]) && !retime_point_is_bezier(&pair[1]) {
                let f = (t - pair[0].pos[0]) / span;
                return pair[0].pos[1] + (pair[1].pos[1] - pair[0].pos[1]) * f;
            }
            let seg = retime_segment_controls(&curve, i);
            let u = retime_bezier_u(&seg, t);
            return retime_cubic(&seg, u)[1];
        }
    }
    t
}

/// Bezier samples for the Warp editor. Sampling by curve parameter keeps the
/// drawn curve exactly on the same cubic segments the renderer evaluates.
pub fn retime_warp_samples(points: &[MaskPoint], steps_per_segment: usize) -> Vec<[f32; 2]> {
    let curve = retime_sorted_points(points);
    if curve.is_empty() {
        return vec![[0.0, 0.0], [1.0, 1.0]];
    }
    let steps = steps_per_segment.max(1);
    let mut out = vec![curve[0].pos];
    for i in 0..curve.len().saturating_sub(1) {
        let seg = retime_segment_controls(&curve, i);
        for step in 1..=steps {
            out.push(retime_cubic(&seg, step as f32 / steps as f32));
        }
    }
    out
}

fn precomp_output_format(path: &str) -> output::OutputFormat {
    if path.to_ascii_lowercase().ends_with(".exr") {
        output::OutputFormat::Exr32
    } else {
        output::OutputFormat::Png8
    }
}

impl Renderer {
    pub fn new() -> Self {
        Self::with_limits(MAX_CACHE_BYTES, MAX_FILE_BYTES)
    }

    /// Mainly useful for tests: bound the caches to a small byte budget.
    pub fn with_limits(cache_limit: usize, file_limit: usize) -> Self {
        Renderer {
            cache: HashMap::new(),
            cache_order: VecDeque::new(),
            cache_bytes: 0,
            cache_limit,
            checkpoints: HashMap::new(),
            checkpoint_order: VecDeque::new(),
            checkpoint_bytes: 0,
            checkpoint_limit: cache_limit / 2,
            files: HashMap::new(),
            source_sizes: HashMap::new(),
            files_order: VecDeque::new(),
            files_bytes: 0,
            file_limit,
            exr_channels: HashMap::new(),
            crypto_sets: HashMap::new(),
            video_info: HashMap::new(),
            depth: depth_map::DepthEngine::new(),
            analysis_target: None,
            analysis_source_dim: None,
            analysis_stream: None,
            analysis_stream_node: None,
            movie_stream: None,
            track_held: 0,
            visiting: HashSet::new(),
            precomp_stack: Vec::new(),
            custool_inputs: HashMap::new(),
            preview_scale: 1.0,
            file_decode_limit: None,
            ocio_config: None,
            ocio_cache: HashMap::new(),
            gpu_scene: None,
            gpu_scene_tried: false,
            volumes: scene::VolumeCache::new(3),
            particle_cpu: scene::particle_system::CpuSimulator::new(),
            particle_config: None,
            roto_brush_cache: HashMap::new(),
            roto_brush_cache_order: VecDeque::new(),
            log: Vec::new(),
            last_expression_error: None,
        }
    }

    /// Set the OpenColorIO config used by `ColorSpace` nodes in OCIO mode.
    ///
    /// The app installs the composition's config before a rebuild, so a comp
    /// that references a custom config converts with that config rather than
    /// with the bundled one.
    pub fn set_colour_config(&mut self, config: Option<Arc<ocio::Config>>) {
        // Compare the source, not the name: two different files can share a
        // `name:` field, and that must still invalidate the resolved chains.
        if self.ocio_config.as_ref().map(|c| c.source.clone())
            == config.as_ref().map(|c| c.source.clone())
        {
            return;
        }
        self.ocio_config = config;
        // Colour-space names and their transforms belong to one config, so a
        // change of config invalidates every resolved chain. Cached prefixes
        // may contain converted pixels and must be rebuilt as well.
        self.ocio_cache.clear();
        self.clear_checkpoints();
    }

    /// Resolve (and memoise) a colour-space pair. Building an ACES chain copies
    /// its tables, which is far too expensive to repeat per frame.
    fn ocio_processor(
        &mut self,
        src: &str,
        dst: &str,
    ) -> Result<Arc<ocio::Processor>, String> {
        let key = (src.to_string(), dst.to_string());
        if let Some(hit) = self.ocio_cache.get(&key) {
            return hit.clone();
        }
        let built = match &self.ocio_config {
            Some(config) => config.processor(src, dst).map(Arc::new),
            None => Err("no OpenColorIO config is loaded".to_string()),
        };
        self.ocio_cache.insert(key, built.clone());
        built
    }

    /// Set the resolution ratio used by pixel-sized parameters. `1.0` is the
    /// normal full-resolution render; the app sets this to the interaction
    /// proxy scale before a preview rebuild.
    pub fn set_preview_scale(&mut self, scale: f32) {
        let scale = scale.clamp(0.05, 1.0);
        if self.preview_scale != scale {
            self.clear_checkpoints();
            self.preview_scale = scale;
        }
    }

    /// Cap the longest side of still images decoded for this renderer's
    /// interactive previews. `None` keeps native resolution. Only previews
    /// are affected: full-resolution rebuilds and export decodes are unchanged.
    pub fn set_file_decode_limit(&mut self, limit: Option<usize>) {
        let limit = limit.filter(|v| *v > 0);
        if self.file_decode_limit != limit {
            self.clear_checkpoints();
            self.file_decode_limit = limit;
        }
    }

    /// Native dimensions of a file that has been loaded by this renderer.
    pub fn source_size(&self, path: &str) -> Option<(usize, usize)> {
        self.source_sizes.get(path).copied()
    }

    fn pf(&self, n: &Node, key: &str) -> f32 {
        n.f(key) * self.preview_scale
    }

    /// Natron-style Transform motion blur: sample the keyed transform across
    /// the shutter interval and average the warped images in premultiplied
    /// linear light. The shutter is expressed in frames and centred on the
    /// current frame unless an offset is authored.
    fn transform2d_motion_blur(
        &self,
        g: &Graph,
        n: &Node,
        img: &Image,
        frame: i32,
        fmt: &Format,
    ) -> Image {
        let samples = n.i("mb_samples").clamp(2, 32) as usize;
        let shutter = n.f("mb_shutter").clamp(0.0, 2.0);
        if shutter <= 0.0 {
            return ops::transform2d(
                img,
                self.pf(n, "x"),
                self.pf(n, "y"),
                n.param("scale_x").map(|p| p.value.as_f32()).unwrap_or(1.0),
                n.param("scale_y").map(|p| p.value.as_f32()).unwrap_or(1.0),
                n.f("angle"),
                n.f("center_x"),
                n.f("center_y"),
                n.b("wrap"),
            );
        }
        let offset = n.f("mb_offset").clamp(-1.0, 1.0);
        let base = g.node(n.id).cloned().unwrap_or_else(|| n.clone());
        let mut acc = Image::new(img.w, img.h);
        let inv = 1.0 / samples as f32;
        for i in 0..samples {
            let u = if samples == 1 {
                0.0
            } else {
                i as f32 / (samples - 1) as f32 - 0.5
            };
            let t = frame as f32 + offset + u * shutter;
            let (sample, _) = crate::script::eval_node_with_errors(&base, g, fmt, t);
            let warped = ops::transform2d(
                img,
                self.pf(&sample, "x"),
                self.pf(&sample, "y"),
                sample.param("scale_x").map(|p| p.value.as_f32()).unwrap_or(1.0),
                sample.param("scale_y").map(|p| p.value.as_f32()).unwrap_or(1.0),
                sample.f("angle"),
                sample.f("center_x"),
                sample.f("center_y"),
                sample.b("wrap"),
            );
            for (dst, src) in acc.px.iter_mut().zip(warped.px.iter()) {
                for c in 0..4 {
                    dst[c] += src[c] * inv;
                }
            }
        }
        acc
    }

    fn pi(&self, n: &Node, key: &str) -> i32 {
        (n.i(key) as f32 * self.preview_scale).round() as i32
    }

    fn pv2(&self, n: &Node, key: &str) -> [f32; 2] {
        n.v2(key).map(|v| v * self.preview_scale)
    }

    /// Uncapped file cache entries keep a full-resolution decoded frame.
    /// Every consumer — cache hits included — must see the current
    /// interaction proxy, otherwise cached footage is combined with
    /// pixel-scaled Transform offsets and jumps while sliders are being
    /// dragged. Capped preview entries (see `set_file_decode_limit`) are
    /// already at interaction size and bypass this resize.
    fn file_frame_for_preview(&self, img: &Arc<Image>) -> Arc<Image> {
        if self.preview_scale >= 1.0 {
            return Arc::clone(img);
        }
        let w = ((img.w as f32 * self.preview_scale).round() as usize).max(1);
        let h = ((img.h as f32 * self.preview_scale).round() as usize).max(1);
        if w == img.w && h == img.h {
            Arc::clone(img)
        } else {
            Arc::new(img.resized(w, h))
        }
    }

    pub fn clear(&mut self) {
        self.cache.clear();
        self.cache_order.clear();
        self.cache_bytes = 0;
        self.clear_checkpoints();
        self.visiting.clear();
        self.last_expression_error = None;
    }

    /// Drop cached render results for one node and every node downstream of
    /// it. `rebuild()` used to call `clear()` for every edit, which discarded
    /// every decoded plate in the comp; a single parameter tweak on a small
    /// node then re-decoded all the footage and felt like a freeze. The file
    /// cache is left alone: only cached composites become stale.
    pub fn invalidate_from(&mut self, g: &Graph, changed: NodeId) {
        let mut affected = std::collections::HashSet::new();
        let mut stack = vec![changed];
        while let Some(id) = stack.pop() {
            if !affected.insert(id) {
                continue;
            }
            for n in &g.nodes {
                if n.inputs.iter().flatten().any(|src| *src == id) {
                    stack.push(n.id);
                }
            }
        }
        let mut bytes = 0usize;
        self.cache.retain(|(id, _, _, _), img| {
            if affected.contains(id) {
                bytes += image_bytes(img);
                false
            } else {
                true
            }
        });
        self.cache_order.retain(|(id, _, _, _)| !affected.contains(id));
        self.cache_bytes = self.cache_bytes.saturating_sub(bytes);
        // A snapshot is only stale when its own node is the edit or sits
        // downstream of it. Checkpoints on independent or upstream static
        // prefixes keep their pixels and signature; dropping every snapshot on
        // any edit forced those branches to rebuild on the next frame.
        let mut checkpoint_bytes = 0usize;
        self.checkpoints.retain(|(id, _), img| {
            if affected.contains(id) {
                checkpoint_bytes += image_bytes(img);
                false
            } else {
                true
            }
        });
        self.checkpoint_order
            .retain(|(id, _)| !affected.contains(id));
        self.checkpoint_bytes = self.checkpoint_bytes.saturating_sub(checkpoint_bytes);
        self.visiting.clear();
        self.last_expression_error = None;
    }

    /// Bytes currently held by the render cache. Used by the Q1 benchmark
    /// harness to report memory use without reaching into private fields.
    pub fn cache_bytes(&self) -> usize {
        self.cache_bytes
    }

    pub fn clear_files(&mut self) {
        self.files.clear();
        self.files_order.clear();
        self.files_bytes = 0;
        self.source_sizes.clear();
        self.exr_channels.clear();
        self.crypto_sets.clear();
        self.video_info.clear();
        self.movie_stream = None;
        self.depth.clear_cache();
        self.clear();
    }

    /// Cached movie geometry, used when tracker analysis wants intrinsic
    /// source dimensions without decoding a full-resolution frame.
    fn video_info(&mut self, path: &str) -> Option<video::VideoInfo> {
        if let Some(info) = self.video_info.get(path) {
            return Some(info.clone());
        }
        let info = video::probe(Path::new(path)).ok()?;
        self.video_info.insert(path.to_string(), info.clone());
        Some(info)
    }

    /// Channel names available in an EXR file, qualified by layer where present.
    pub fn channels_for(&mut self, path: &str) -> Vec<String> {
        if !path.to_ascii_lowercase().ends_with(".exr") {
            return Vec::new();
        }
        if let Some(names) = self.exr_channels.get(path) {
            return names.clone();
        }
        let names = exr_io::channel_names(path).unwrap_or_default();
        self.exr_channels.insert(path.to_string(), names.clone());
        names
    }

    /// Cached Cryptomatte header discovery for the inspector and renderer.
    pub fn cryptomatte_sets_for(&mut self, path: &str) -> Vec<CryptomatteSet> {
        if path.trim().is_empty() {
            return Vec::new();
        }
        if let Some(sets) = self.crypto_sets.get(path) {
            return sets.clone();
        }
        let sets = exr_io::cryptomatte_sets(path).unwrap_or_default();
        self.crypto_sets.insert(path.to_string(), sets.clone());
        sets
    }

    /// Read a pattern/search window as independent pixel dimensions. The
    /// scalar form only survives in old in-memory nodes; saved projects are
    /// widened by the load migration.
    fn tracker_size(node: &Node, key: &str, min: f32) -> [f32; 2] {
        match node.param(key).map(|p| &p.value) {
            Some(Value::Vec2(v)) => [v[0].max(min), v[1].max(min)],
            Some(Value::Int(v)) => [*v as f32; 2],
            _ => [min, min],
        }
    }

    /// Analyse a tracker node by matching its input frames and writing one
    /// linear key per frame. Matching is subpixel via parabolic refinement,
    /// and stored coordinates remain normalised to the source frame.
    #[cfg(test)]
    pub fn analyze_tracker(
        &mut self,
        g: &mut Graph,
        id: NodeId,
        from: i32,
        to: i32,
        fmt: &Format,
    ) -> Result<usize, String> {
        self.analyze_tracker_inner(g, id, from, to, fmt, None, |_, _, _, _| {})
    }

    /// Cancel/progress-aware variant used by the background tracker worker.
    /// `cancel` is checked between frames so long analyses stay interruptible.
    /// The callback receives the newly keyed points so the UI can stream each
    /// result into the viewer instead of waiting for the whole analysis.
    pub fn analyze_tracker_inner<F>(
        &mut self,
        g: &mut Graph,
        id: NodeId,
        from: i32,
        to: i32,
        fmt: &Format,
        cancel: Option<&AtomicBool>,
        progress: F,
    ) -> Result<usize, String>
    where
        F: FnMut(usize, usize, i32, &[[f32; 2]]),
    {
        self.analyze_tracker_inner_with_quality(g, id, from, to, fmt, cancel, progress, None)
    }

    /// Quality-aware variant used by autotrack. `quality` accumulates across
    /// all spans of a bidirectional analysis; the caller computes the final
    /// scores after both spans and writes them back with
    /// [`apply_track_confidence`].
    pub fn analyze_tracker_inner_with_quality<F>(
        &mut self,
        g: &mut Graph,
        id: NodeId,
        from: i32,
        to: i32,
        fmt: &Format,
        cancel: Option<&AtomicBool>,
        progress: F,
        mut quality: Option<&mut tracking::TrackQuality>,
    ) -> Result<usize, String>
    where
        F: FnMut(usize, usize, i32, &[[f32; 2]]),
    {
        // Analyse at full project resolution, the way Natron does. A 21 px
        // pattern keeps all 441 pixels here; at half resolution it shrank to
        // 11x11, which is not distinctive enough on real footage and let a
        // decoy win the match. The search is a pyramid pass, so the extra
        // pixels cost far less than the template size suggests.
        const ANALYSIS_SCALE: f32 = 1.0;
        let target = (
            ((fmt.width as f32 * ANALYSIS_SCALE).round() as usize).max(16),
            ((fmt.height as f32 * ANALYSIS_SCALE).round() as usize).max(16),
        );
        self.analysis_target = Some(target);
        self.analysis_source_dim = None;
        self.track_held = 0;
        // If the upstream branch is a movie FileIn (possibly behind Nulls),
        // stream the whole range through one FFmpeg process at proxy size.
        let source = g
            .node(id)
            .and_then(|n| n.inputs.first().copied().flatten());
        if let Some(source) = source {
            if let Some(file) = tracker_file_source(g, source, fmt, from, to) {
                let step = if to >= from { 1 } else { -1 };
                // Analysis indexes the clip by frame number, so the stream has
                // to seek at the clip's rate. Using the project rate decoded a
                // different frame whenever the two disagreed.
                let clip_fps = self
                    .video_info(&file.path)
                    .map(|info| info.fps)
                    .unwrap_or(fmt.fps);
                if let Ok(stream) = video::FrameStream::new(
                    Path::new(&file.path),
                    file.start_index,
                    clip_fps,
                    file.count,
                    step,
                    target.0,
                    target.1,
                    file.premult,
                    file.linear,
                ) {
                    self.analysis_stream_node = Some(file.id);
                    self.analysis_stream = Some(stream);
                }
            }
        }
        let result = self.analyze_tracker_impl(
            g,
            id,
            from,
            to,
            fmt,
            cancel,
            progress,
            target,
            quality.as_deref_mut(),
        );
        self.analysis_target = None;
        self.analysis_source_dim = None;
        self.analysis_stream = None;
        self.analysis_stream_node = None;
        result
    }

    fn analyze_tracker_impl<F>(
        &mut self,
        g: &mut Graph,
        id: NodeId,
        from: i32,
        to: i32,
        fmt: &Format,
        cancel: Option<&AtomicBool>,
        mut progress: F,
        target: (usize, usize),
        mut quality: Option<&mut tracking::TrackQuality>,
    ) -> Result<usize, String>
    where
        F: FnMut(usize, usize, i32, &[[f32; 2]]),
    {
        let from = from.clamp(fmt.start, fmt.end);
        let to = to.clamp(fmt.start, fmt.end);
        let (
            kind,
            source,
            start_points,
            interp,
            pattern_px,
            search_px,
            predict,
            min_score,
            min_margin,
            grid,
            score,
            action,
            blur,
            ref_mode,
        ) = {
            let node = g.node(id).ok_or("no tracker node")?;
            // The unified Camera Tracker owns the same 2D point curve as
            // Tracking 2D. It deliberately hides pattern/search controls, so
            // the matcher uses fixed, conservative defaults below instead of
            // asking the artist for parameters the simplified UI does not
            // expose. Refusing the node here made Auto Track seed its points
            // and then fail instantly with "node is not a tracker".
            let camera_tracker = node.kind == NodeKind::CameraTracker3D;
            if !matches!(
                node.kind,
                NodeKind::Tracking2D | NodeKind::PlanarTracker | NodeKind::CameraTracker3D
            ) {
                return Err("node is not a tracker".into());
            }
            let source = node
                .inputs
                .first()
                .copied()
                .flatten()
                .ok_or("connect an input before tracking")?;
            let param = node.param("points").ok_or("tracker has no points")?;
            let start = sanitize_points(&value_points(&param.value_at(from as f32)));
            if start.is_empty() {
                return Err("add at least one track point first".into());
            }
            if node.kind == NodeKind::PlanarTracker && start.len() < 4 {
                return Err("a planar tracker needs four corners".into());
            }
            let interp = param
                .key_at(from as f32)
                .map(|k| k.interp)
                .unwrap_or(Interp::Linear);
            let number = |key: &str, default: f32| {
                node.param(key)
                    .map(|p| p.value.as_f32())
                    .unwrap_or(default)
            };
            // Pattern and search sizes are stored in source-image pixels,
            // matching Natron. Convert them after the first source frame is
            // rendered, because FileIn keeps its intrinsic resolution instead
            // of always using the project format.
            (
                node.kind,
                source,
                start,
                interp,
                if camera_tracker {
                    [21.0, 21.0]
                } else {
                    Self::tracker_size(node, "pattern", 3.0)
                },
                if camera_tracker {
                    [71.0, 71.0]
                } else {
                    Self::tracker_size(node, "search", 5.0)
                },
                if camera_tracker {
                    1.0
                } else {
                    number("predict", 1.0)
                },
                if camera_tracker {
                    0.75
                } else {
                    node.f("min_score")
                },
                if camera_tracker {
                    0.05
                } else {
                    node.f("margin")
                },
                if camera_tracker {
                    5
                } else {
                    node.i("grid") as usize
                },
                if camera_tracker {
                    3
                } else {
                    node.e("score")
                },
                if camera_tracker {
                    0
                } else {
                    node.e("action")
                },
                if camera_tracker {
                    0.9
                } else {
                    number("pre_blur", 0.9)
                },
                if camera_tracker {
                    0
                } else {
                    node.e("ref_mode")
                },
            )
        };

        let (analysis_w, analysis_h) = target;
        let analysis_fmt = Format {
            width: analysis_w as u32,
            height: analysis_h as u32,
            ..fmt.clone()
        };
        let step = if to >= from { 1 } else { -1 };
        let total = (to - from).unsigned_abs() as usize;
        let mut previous = self
            .render(g, source, from, &analysis_fmt)
            .ok_or_else(|| format!("could not render frame {}", from))?;
        // FileIn records its intrinsic size before analysis downscaling, so
        // pixel pattern/search sizes keep the same meaning as in the viewer.
        let source_dim = self
            .analysis_source_dim
            .unwrap_or((previous.w, previous.h));
        if previous.w != analysis_w || previous.h != analysis_h {
            previous = Arc::new(previous.resized(analysis_w, analysis_h));
        }
        let min_dim = source_dim.0.min(source_dim.1).max(1) as f32;
        let analysis_min = analysis_w.min(analysis_h).max(1) as f32;
        // Natron-style full-window sizes are converted once to analysis-pixel
        // radii. Each axis is independent: a tall, narrow search window can
        // follow a vertical pan without paying for an equally wide horizontal
        // scan. The template is sampled from the first frame and kept fixed.
        let mut pattern_radius = [0usize; 2];
        let mut search_half = [0usize; 2];
        for axis in 0..2 {
            let pattern = (pattern_px[axis] / min_dim).clamp(0.002, 0.5);
            let search = (search_px[axis] / min_dim).clamp(pattern * 1.5, 1.0);
            pattern_radius[axis] = (analysis_min * pattern * 0.5).round().max(1.0) as usize;
            search_half[axis] = (analysis_min * search * 0.5)
                .round()
                .max((pattern_radius[axis] + 1) as f32) as usize;
        }
        let reference = previous.clone();
        let reference_points = start_points.clone();
        let mut working = start_points.clone();
        set_points_key(g, id, from, &working, interp);
        // Seed the UI preview at the starting frame as well.
        progress(0, total, from, &working);
        // The unified Camera Tracker owns individual points just like
        // Tracking 2D; only PlanarTracker fits a quad from a feature grid.
        let point_tracker = matches!(kind, NodeKind::Tracking2D | NodeKind::CameraTracker3D);
        if point_tracker {
            if let Some(q) = quality.as_deref_mut() {
                q.ensure_tracks(working.len());
                q.written_frames.push(from);
            }
        }
        // The tracker owns template pyramids, velocity and confidence history
        // for the whole analysis, so a prediction can build up across frames.
        let pattern_options = || tracking::PatternOptions {
            pattern_radius,
            search_half,
            predict,
            min_score: min_score.max(0.0),
            min_margin: min_margin.max(0.0),
            score,
            action,
            blur,
            ref_mode,
        };
        // A planar tracker tracks the same way, just over a grid of features
        // inside its quad instead of the user's points. Sharing the matcher is
        // what gives the plane the same prediction, wide retry and lock checks.
        let quad_for_planar = if kind == NodeKind::PlanarTracker {
            Some(four_corners(&start_points).ok_or("a planar tracker needs four corners")?)
        } else {
            None
        };
        let (tracked_points, start_grid) = if let Some(quad) = quad_for_planar {
            let grid_points = tracking::planar_grid(&quad, grid);
            (grid_points.clone(), grid_points)
        } else {
            (reference_points.clone(), Vec::new())
        };
        let mut pattern_tracker =
            tracking::PatternTracker::new(&reference, &tracked_points, pattern_options());
        let mut previous_quad = quad_for_planar.unwrap_or([
            [0.0, 0.0],
            [1.0, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
        ]);
        let mut frames = 0usize;
        let mut held = 0usize;
        let mut frame = from;
        while frame != to {
            if cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
                return Ok(frames);
            }
            frame += step;
            let mut current = self
                .render(g, source, frame, &analysis_fmt)
                .ok_or_else(|| format!("could not render frame {}", frame))?;
            if current.w != analysis_w || current.h != analysis_h {
                current = Arc::new(current.resized(analysis_w, analysis_h));
            }
            let matches = pattern_tracker.step(&previous, &current, pattern_options());
            if point_tracker {
                if let Some(q) = quality.as_deref_mut() {
                    q.observe(&matches, frame);
                }
            }
            let stop_analysis = matches.iter().any(|m| m.stop);
            if matches.iter().any(|m| m.held) {
                held += 1;
            }
            if point_tracker {
                working = matches.iter().map(|m| m.pos).collect();
            } else {
                let quad = quad_for_planar.ok_or("a planar tracker needs four corners")?;
                let corners = tracking::fit_planar(
                    &start_grid,
                    &matches,
                    quad,
                    previous_quad,
                    [analysis_w, analysis_h],
                    search_half,
                    min_score,
                );
                previous_quad = corners;
                working = corners.to_vec();
            }
            working = sanitize_points(&working);
            set_points_key(g, id, frame, &working, interp);
            previous = current;
            frames += 1;
            progress(frames, total, frame, &working);
            if stop_analysis {
                break;
            }
        }
        self.track_held = held;
        self.note(if held > 0 {
            format!(
                "{} tracked {} frame(s) from {} to {}, {} held (no confident match)",
                g.node(id).map(|n| n.name.clone()).unwrap_or_default(),
                frames,
                from,
                to,
                held
            )
        } else {
            format!(
                "{} tracked {} frame(s) from {} to {}",
                g.node(id).map(|n| n.name.clone()).unwrap_or_default(),
                frames,
                from,
                to
            )
        });
        Ok(frames)
    }

    fn touch_cache(&mut self, key: CacheKey) {
        if let Some(pos) = self.cache_order.iter().position(|k| *k == key) {
            if let Some(k) = self.cache_order.remove(pos) {
                self.cache_order.push_back(k);
            }
        } else {
            self.cache_order.push_back(key);
        }
    }

    fn clear_checkpoints(&mut self) {
        self.checkpoints.clear();
        self.checkpoint_order.clear();
        self.checkpoint_bytes = 0;
    }

    fn touch_checkpoint(&mut self, key: CheckpointKey) {
        if let Some(pos) = self.checkpoint_order.iter().position(|k| k == &key) {
            if let Some(k) = self.checkpoint_order.remove(pos) {
                self.checkpoint_order.push_back(k);
            }
        } else {
            self.checkpoint_order.push_back(key);
        }
    }

    fn trim_checkpoints(&mut self) {
        while self.checkpoint_bytes > self.checkpoint_limit {
            let Some(key) = self.checkpoint_order.pop_front() else {
                break;
            };
            if let Some(img) = self.checkpoints.remove(&key) {
                self.checkpoint_bytes = self.checkpoint_bytes.saturating_sub(image_bytes(&img));
            }
        }
    }

    fn touch_file(&mut self, key: &str) {
        if let Some(pos) = self.files_order.iter().position(|k| k == key) {
            if let Some(k) = self.files_order.remove(pos) {
                self.files_order.push_back(k);
            }
        } else {
            self.files_order.push_back(key.to_string());
        }
    }

    fn movie_stream_key(path: &str, premult: bool, linear: bool) -> String {
        format!("{}|{}|{}", path, premult, linear)
    }

    /// Next frame for movie playback, reusing one decoder across a short run
    /// of consecutive frames. Returns `None` when no stream is available so
    /// the caller can fall back to the frame-exact single-frame decode.
    fn movie_playback_frame(
        &mut self,
        path: &str,
        index: usize,
        premult: bool,
        linear: bool,
    ) -> Option<Image> {
        let key = Self::movie_stream_key(path, premult, linear);
        let ready = self
            .movie_stream
            .as_ref()
            .map(|(k, s)| k == &key && s.matches(index))
            .unwrap_or(false);
        if ready {
            let next = match self.movie_stream.as_mut() {
                Some((_, s)) => s.next_image(),
                None => return None,
            };
            return match next {
                Ok(img) => Some(img),
                Err(e) => {
                    self.note(format!("FileIn: playback stream: {e}"));
                    self.movie_stream = None;
                    None
                }
            };
        }
        // A backwards scrub or a jump is served from `files` when possible;
        // on a miss, restart the decoder exactly at the requested frame.
        self.movie_stream = None;
        let info = self.video_info(path)?;
        if index >= info.frames {
            return None;
        }
        let count = MOVIE_PLAYBACK_BATCH.min(info.frames.saturating_sub(index));
        let mut stream = video::FrameStream::native(
            Path::new(path),
            index,
            info.fps,
            count,
            info.width,
            info.height,
            premult,
            linear,
        )
        .ok()?;
        let img = stream.next_image().ok()?;
        self.movie_stream = Some((key, stream));
        Some(img)
    }

    fn trim_cache(&mut self) {
        while self.cache_bytes > self.cache_limit {
            let Some(k) = self.cache_order.pop_front() else {
                break;
            };
            if let Some(img) = self.cache.remove(&k) {
                self.cache_bytes = self.cache_bytes.saturating_sub(image_bytes(&img));
            }
        }
    }

    /// Find an already-rendered frame of `id` whose pixel dimensions match
    /// the requested size. The normal cache key includes the format used for
    /// the render, so a mask rendered inside a Merge can otherwise be
    /// recomputed at a second format even though the exact pixels are already
    /// resident. Matching by node, frame and dimensions is safe: the cached
    /// image is the same node's output at the frame we want.
    fn cached_image_for_size(
        &mut self,
        id: NodeId,
        frame: i32,
        w: usize,
        h: usize,
    ) -> Option<Arc<Image>> {
        let key = self.cache.iter().find_map(|(k, img)| {
            if k.0 == id && k.1 == frame && img.w == w && img.h == h {
                Some(*k)
            } else {
                None
            }
        })?;
        let img = self.cache.get(&key)?.clone();
        self.touch_cache(key);
        Some(img)
    }

    fn touch_roto_brush_cache(&mut self, key: (NodeId, i32, String)) {
        if let Some(pos) = self.roto_brush_cache_order.iter().position(|k| k == &key) {
            if let Some(k) = self.roto_brush_cache_order.remove(pos) {
                self.roto_brush_cache_order.push_back(k);
            }
        } else {
            self.roto_brush_cache_order.push_back(key);
        }
        while self.roto_brush_cache_order.len() > 32 {
            if let Some(old) = self.roto_brush_cache_order.pop_front() {
                self.roto_brush_cache.remove(&old);
            }
        }
    }

    fn trim_files(&mut self) {
        // Keep the newest frame even when it is larger than the budget. A
        // single 8K still can exceed 256 MB; evicting it immediately made
        // every proxy rebuild decode the file again and froze node dragging.
        while self.files_bytes > self.file_limit && self.files.len() > 1 {
            let Some(k) = self.files_order.pop_front() else {
                break;
            };
            if let Some(img) = self.files.remove(&k) {
                self.files_bytes = self.files_bytes.saturating_sub(image_bytes(&img));
            }
        }
    }

    /// Frames the last tracker analysis had to hold, drained by the caller so
    /// the UI can report them.
    pub fn take_track_held(&mut self) -> usize {
        std::mem::take(&mut self.track_held)
    }

    /// Load the VDB frames referenced by a compiled scene into the bounded
    /// cache. This pass only acquires data; no volume shading is done yet.
    fn load_volumes(&mut self, volumes: &[scene::CompiledVolume], frame: i32) {
        if volumes.is_empty() {
            return;
        }
        let limit = volumes.iter().map(|v| v.cache_frames).max().unwrap_or(3);
        self.volumes.configure(limit);
        let mut notes = Vec::new();
        for volume in volumes {
            let path = volume_path(volume, frame);
            if path.trim().is_empty() {
                notes.push(format!("VdbIn {}: no VDB file set", volume.name));
                continue;
            }
            match self.volumes.load(Path::new(&path), frame) {
                Ok(loaded) => {
                    for grid in &loaded.grids {
                        if !scene::wants_grid(&volume.grids, &grid.name) {
                            continue;
                        }
                        if !grid.sampled {
                            notes.push(format!(
                                "VdbIn {}: grid {} has an unsupported type ({}) and is not sampled",
                                volume.name, grid.name, grid.grid_type
                            ));
                        }
                    }
                }
                Err(error) => notes.push(format!(
                    "VdbIn {}: cannot read {} ({error})",
                    volume.name, path
                )),
            }
        }
        for note in notes {
            self.note(note);
        }
    }

    pub fn note(&mut self, msg: impl Into<String>) {
        self.log.push(msg.into());
        if self.log.len() > 200 {
            self.log.remove(0);
        }
    }

    /// Record an expression failure without hiding it in the render result.
    pub fn report_expression_error(&mut self, error: impl Into<String>) {
        let msg: String = error.into();
        self.note(msg.clone());
        self.last_expression_error = Some(msg);
    }

    /// Consume the newest expression failure for UI display.
    pub fn take_last_expression_error(&mut self) -> Option<String> {
        self.last_expression_error.take()
    }

    /// True when a node's pixels are the same on every frame for a fixed set
    /// of parameters. The list is deliberately conservative: nodes that read
    /// time implicitly (retime, trackers, particles, temporal filters and 3D
    /// scenes) are excluded even when their own knobs are static.
    fn node_is_checkpoint_static(n: &Node) -> bool {
        if n
            .params
            .iter()
            .any(|p| !p.keys.is_empty() || p.expression.is_some())
        {
            return false;
        }
        match n.kind {
            NodeKind::FileIn => {
                let raw = n.t("path");
                !video::is_video(&raw)
                    && !n.b("sequence")
                    && expand_path(&raw, 0) == expand_path(&raw, 1)
            }
            NodeKind::Roto => {
                !n.b("track_enable")
                    && roto::decode(n)
                        .iter()
                        .all(|s| s.lifetime == 0 && s.time_offset == 0)
            }
            NodeKind::Background
            | NodeKind::ColorWheel
            | NodeKind::Ramp
            | NodeKind::Noise
            | NodeKind::Checkerboard
            | NodeKind::DrawMask
            | NodeKind::Text
            | NodeKind::Add
            | NodeKind::Brightness
            | NodeKind::ContrastLum
            | NodeKind::ContrastRGB
            | NodeKind::Gamma
            | NodeKind::Invert
            | NodeKind::Fade
            | NodeKind::Expand
            | NodeKind::Compress
            | NodeKind::Clamp
            | NodeKind::AdjustHSV
            | NodeKind::HueCurves
            | NodeKind::ColorCorrect
            | NodeKind::ColorSpace
            | NodeKind::ColorLookup
            | NodeKind::Grade
            | NodeKind::ChannelsManager
            | NodeKind::ColorSuppress
            | NodeKind::Saturation
            | NodeKind::Blur
            | NodeKind::Sharpen
            | NodeKind::Glow
            | NodeKind::Defocus
            | NodeKind::Erode
            | NodeKind::IDistort
            | NodeKind::DirectionalBlur
            | NodeKind::Godray
            | NodeKind::Soften
            | NodeKind::GridWarp
            | NodeKind::Deform
            | NodeKind::LensDistorsion
            | NodeKind::STMap
            | NodeKind::EdgeDetect
            | NodeKind::NormalMap
            | NodeKind::Relight2D
            | NodeKind::Normalize
            | NodeKind::LumaKey
            | NodeKind::ChromaKey
            | NodeKind::DiffKey
            | NodeKind::Speck
            | NodeKind::SpeckColor
            | NodeKind::Cryptomatte
            | NodeKind::Lightwrap
            | NodeKind::Merge
            | NodeKind::MultiMerge
            | NodeKind::KeyMix
            | NodeKind::ZCompose
            | NodeKind::Premult
            | NodeKind::Unpremult
            | NodeKind::Switch
            | NodeKind::Transform
            | NodeKind::Move2D
            | NodeKind::Rotate
            | NodeKind::Scale
            | NodeKind::CornerPin
            | NodeKind::Crop
            | NodeKind::Reformat
            | NodeKind::DeepTransform
            | NodeKind::DeepBlur
            | NodeKind::Null => true,
            _ => false,
        }
    }

    /// Signature of a complete static prefix ending at `id`. `None` means the
    /// branch is time-dependent and must keep using the frame-addressed cache.
    fn checkpoint_signature(&self, g: &Graph, id: NodeId, fmt: &Format) -> Option<String> {
        #[derive(serde::Serialize)]
        struct SigNode<'a> {
            id: NodeId,
            kind: NodeKind,
            params: &'a [crate::model::Param],
            inputs: &'a [Option<NodeId>],
            bypass: bool,
        }
        #[derive(serde::Serialize)]
        struct Sig<'a> {
            format: &'a Format,
            preview_scale: u32,
            nodes: Vec<SigNode<'a>>,
        }

        let mut seen = HashSet::new();
        let mut stack = vec![id];
        let mut nodes = Vec::new();
        while let Some(node_id) = stack.pop() {
            if !seen.insert(node_id) {
                continue;
            }
            let n = g.node(node_id)?;
            if n.kind == NodeKind::Backdrop {
                continue;
            }
            if !Self::node_is_checkpoint_static(n) {
                return None;
            }
            nodes.push(SigNode {
                id: n.id,
                kind: n.kind,
                params: &n.params,
                inputs: &n.inputs,
                bypass: n.bypass,
            });
            stack.extend(n.inputs.iter().flatten().copied());
        }
        nodes.sort_unstable_by_key(|n| n.id);
        serde_json::to_string(&Sig {
            format: fmt,
            preview_scale: self.preview_scale.to_bits(),
            nodes,
        })
        .ok()
    }

    pub fn render(
        &mut self,
        g: &Graph,
        id: NodeId,
        frame: i32,
        fmt: &Format,
    ) -> Option<Arc<Image>> {
        let key = (id, frame, fmt.width, fmt.height);
        if let Some(img) = self.cache.get(&key).cloned() {
            self.touch_cache(key);
            return Some(img);
        }
        // Reformat and Merge are natural edit boundaries. When everything
        // feeding one is time-independent, reuse its last rendered pixels on
        // later frames instead of rebuilding the whole prefix. Animated or
        // temporal branches simply keep the normal frame-addressed behaviour.
        let checkpoint_key = if matches!(
            g.node(id).map(|n| n.kind),
            Some(NodeKind::Reformat | NodeKind::Merge)
        ) {
            self.checkpoint_signature(g, id, fmt).map(|sig| (id, sig))
        } else {
            None
        };
        if let Some(key) = checkpoint_key.as_ref() {
            if let Some(img) = self.checkpoints.get(key).cloned() {
                self.touch_checkpoint(key.clone());
                return Some(img);
            }
        }
        // Resolve expressions and animation for this frame. The clone then
        // feeds every existing typed accessor unchanged (f/c/v2/points/...).
        // Failures are reported instead of silently falling back to the stored
        // value; the baked node still uses that value so rendering continues.
        let (node, errors) = crate::script::eval_node_with_errors(g.node(id)?, g, fmt, frame as f32);
        for error in errors {
            self.report_expression_error(error.to_string());
        }
        if !self.visiting.insert(id) {
            return None;
        }
        // Operators that merely transform pixels should keep the incoming
        // alpha convention even when their internal helper allocates a fresh
        // buffer. Resolve it before eval so the input is still cached from the
        // operator's own connection pass.
        let inherited_alpha_state = if inherits_primary_input_alpha_state(node.kind) {
            self.slot(g, &node, 0, frame, fmt)
                .map(|img| img.alpha_state)
        } else {
            None
        };
        let mut img = self.eval(g, &node, frame, fmt);
        self.visiting.remove(&id);
        if let Some(state) = inherited_alpha_state {
            if img.alpha_state != state {
                img = Arc::new(img.as_ref().clone().with_alpha_state(state));
            }
        }
        let img = self.apply_strength(g, &node, &img, frame, fmt);
        // OFX nodes with a Mask clip receive the graph mask as a real OFX
        // clip; applying the universal mask again would square soft edges.
        let use_universal_mask = node.kind != NodeKind::Ofx
            || !ofx::plugin_has_clip(&node.t("plugin"), "Mask");
        let img = if use_universal_mask {
            self.apply_mask(g, &node, &img, frame, fmt)
        } else {
            img
        };
        self.cache.insert(key, img.clone());
        self.cache_order.push_back(key);
        self.cache_bytes += image_bytes(&img);
        self.trim_cache();
        if let Some(key) = checkpoint_key {
            let bytes = image_bytes(&img);
            if self.checkpoints.insert(key.clone(), img.clone()).is_none() {
                self.checkpoint_bytes += bytes;
            }
            self.touch_checkpoint(key);
            self.trim_checkpoints();
        }
        Some(img)
    }

    fn slot(
        &mut self,
        g: &Graph,
        n: &Node,
        i: usize,
        frame: i32,
        fmt: &Format,
    ) -> Option<Arc<Image>> {
        if let Some(img) = self.custool_inputs.get(&(n.id, i)).cloned() {
            return Some(img);
        }
        let src = *n.inputs.get(i)?;
        src.and_then(|s| self.render(g, s, frame, fmt))
    }

    /// Render a Precomp either from its pre-rendered frame sequence or by
    /// loading the referenced `.noda` project and rendering its output node.
    fn render_precomp(&mut self, n: &Node, frame: i32, fmt: &Format) -> Image {
        let (fw, fh) = (fmt.width as usize, fmt.height as usize);
        let path = n.t("project");
        if path.trim().is_empty() {
            self.note("Precomp: no project file selected");
            return Image::missing(fw, fh);
        }
        let canonical = std::fs::canonicalize(&path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.clone());
        if self.precomp_stack.iter().any(|p| p == &canonical) {
            self.note(format!("Precomp: circular reference {}", path));
            return Image::missing(fw, fh);
        }
        let sequence = n.t("sequence");
        if n.b("pre_render") && !sequence.trim().is_empty() {
            let format = precomp_output_format(&sequence);
            let pick = |f: i32| {
                let expanded = output::frame_path(&sequence, f, format);
                if !std::path::Path::new(&expanded).exists() {
                    return None;
                }
                load_image(&expanded, true, false).ok()
            };
            let mut chosen = pick(frame);
            if chosen.is_none() {
                let first = n.i("first");
                let last = n.i("last").max(first);
                match n.e("on_error") {
                    0 => {
                        let mut f = frame.min(last) - 1;
                        while f >= first {
                            if let Some(img) = pick(f) {
                                chosen = Some(img);
                                break;
                            }
                            f -= 1;
                        }
                    }
                    1 => {
                        let mut f = frame.max(first) + 1;
                        while f <= last {
                            if let Some(img) = pick(f) {
                                chosen = Some(img);
                                break;
                            }
                            f += 1;
                        }
                    }
                    2 => {
                        let mut distance = 1i32;
                        while distance <= (last - first).max(1) && chosen.is_none() {
                            for f in [frame - distance, frame + distance] {
                                if f >= first && f <= last {
                                    if let Some(img) = pick(f) {
                                        chosen = Some(img);
                                        break;
                                    }
                                }
                            }
                            distance += 1;
                        }
                    }
                    4 => return Image::new(fw, fh),
                    _ => {}
                }
            }
            return match chosen {
                Some(img) => {
                    if img.w == fw && img.h == fh {
                        img
                    } else {
                        img.resized(fw, fh)
                    }
                }
                None => {
                    self.note(format!("Precomp: missing sequence frame {}", frame));
                    Image::missing(fw, fh)
                }
            };
        }

        let project = match Project::load(std::path::Path::new(&canonical)) {
            Ok(p) => p,
            Err(e) => {
                self.note(format!("Precomp: cannot load {}: {}", path, e));
                return Image::missing(fw, fh);
            }
        };
        let requested = n.i("output_node").max(0) as NodeId;
        let id = if requested > 0 {
            requested
        } else {
            match project.viewer {
                Some(id) => id,
                None => {
                    self.note(format!("Precomp: {} has no Viewer output", path));
                    return Image::missing(fw, fh);
                }
            }
        };
        if project.graph.node(id).is_none() {
            self.note(format!("Precomp: output node {} not found", id));
            return Image::missing(fw, fh);
        }
        let mut child = Renderer::with_limits(self.cache_limit, self.file_limit);
        child.set_preview_scale(self.preview_scale);
        child.file_decode_limit = self.file_decode_limit;
        child.precomp_stack = self.precomp_stack.clone();
        child.precomp_stack.push(canonical);
        let rendered = child.render(&project.graph, id, frame, fmt);
        self.log.extend(child.log);
        match rendered {
            Some(img) => {
                if img.w == fw && img.h == fh {
                    (*img).clone()
                } else {
                    img.resized(fw, fh)
                }
            }
            None => {
                self.note(format!("Precomp: output node {} returned no image", id));
                Image::missing(fw, fh)
            }
        }
    }

    /// Render a `.custools` definition. The instance's exposed controls are
    /// copied into the private graph, and its input image is injected into the
    /// definition's Input node so the tool behaves like a single operator.
    fn render_custools(&mut self, g: &Graph, n: &Node, frame: i32, fmt: &Format) -> Image {
        let (fw, fh) = (fmt.width as usize, fmt.height as usize);
        let path = n.t("custools_file");
        if path.trim().is_empty() {
            self.note("Custools: no custom tool file selected");
            return Image::missing(fw, fh);
        }
        let canonical = std::fs::canonicalize(&path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.clone());
        let stack_key = format!("custool:{}", canonical);
        if self.precomp_stack.iter().any(|p| p == &stack_key) {
            self.note(format!("Custools: circular reference {}", path));
            return Image::missing(fw, fh);
        }
        let definition = match CustoolDefinition::load(std::path::Path::new(&path)) {
            Ok(def) => def,
            Err(e) => {
                self.note(format!("Custools: {}", e));
                return Image::missing(fw, fh);
            }
        };
        let input = self
            .slot(g, n, 0, frame, fmt)
            .unwrap_or_else(|| self.blank(fmt));
        let mut inner = definition.graph.clone();
        for binding in &definition.exposed {
            let Some(value) = n.param(&binding.key).cloned() else { continue };
            if let Some(node) = inner.node_mut(binding.node) {
                if let Some(param) = node.param_mut(&binding.param) {
                    // Keep the internal knob's key, label, group and range.
                    // Only the artist-controlled state crosses the boundary,
                    // otherwise the renderer would no longer find `color`,
                    // `amount`, etc. under their native keys.
                    param.value = value.value.clone();
                    param.keys = value.keys.clone();
                    param.expression = value.expression.clone();
                    param.expression_language = value.expression_language;
                    param.pre_repeat = value.pre_repeat;
                    param.post_repeat = value.post_repeat;
                }
            }
        }
        let mut child = Renderer::with_limits(self.cache_limit, self.file_limit);
        child.set_preview_scale(self.preview_scale);
        child.file_decode_limit = self.file_decode_limit;
        child.precomp_stack = self.precomp_stack.clone();
        child.precomp_stack.push(stack_key);
        if let Some(slot) = definition.inputs.first() {
            child.custool_inputs.insert((slot.node, slot.slot), input);
        }
        let rendered = child.render(&inner, definition.output, frame, fmt);
        self.log.extend(child.log);
        match rendered {
            Some(img) => {
                if img.w == fw && img.h == fh {
                    (*img).clone()
                } else {
                    img.resized(fw, fh)
                }
            }
            None => {
                self.note(format!(
                    "Custools: {} output node {} returned no image",
                    definition.name, definition.output
                ));
                Image::missing(fw, fh)
            }
        }
    }

    /// The last input of every node is a mask. It mixes between the node's
    /// unmodified input (transparent for sources) and its result, using the
    /// mask's alpha. For multi-input layer nodes the background is the
    /// unmodified baseline, so a mask restricts the merge to part of the frame.
    fn apply_mask(
        &mut self,
        g: &Graph,
        n: &Node,
        result: &Arc<Image>,
        frame: i32,
        fmt: &Format,
    ) -> Arc<Image> {
        let Some(mask_id) = n.inputs.get(n.kind.mask_slot()).copied().flatten() else {
            // No mask: hand back the same allocation. Cloning the Image here
            // copied every pixel of every unmasked node on every evaluation.
            return Arc::clone(result);
        };
        // Roto and other generated mattes store normalised points. They must
        // be rasterised in the masked node's own output space, which is not
        // necessarily the project format (Merge takes its size from the
        // background branch). Rendering at `fmt` and sampling the top-left
        // corner would displace and stretch the matte.
        let mask_fmt = Format {
            width: result.w.max(1) as u32,
            height: result.h.max(1) as u32,
            fps: fmt.fps,
            start: fmt.start,
            end: fmt.end,
        };
        let mask = match self.cached_image_for_size(mask_id, frame, result.w, result.h) {
            Some(img) => img,
            None => match self.render(g, mask_id, frame, &mask_fmt) {
                Some(img) => img,
                None => return Arc::clone(result),
            },
        };
        // Source masks keep their intrinsic size; fit them to the result so
        // the sampling below compares matching pixel coordinates.
        let mask = if mask.w == result.w && mask.h == result.h {
            mask
        } else {
            Arc::new(mask.resized(result.w, result.h))
        };
        let channel = n.e("mask_channel");
        let invert = n.b("mask_invert");
        let combine = n.e("mask_combine");

        let baseline_slot = effect_baseline_slot(n);
        let baseline = if n.kind.is_source() {
            None
        } else {
            self.slot(g, n, baseline_slot, frame, fmt)
        };
        // Strength/mask blending operates on stored pixels. Bring the baseline
        // into the result's alpha convention first so a Straight result is not
        // mixed with premultiplied colour (and vice versa).
        let baseline = baseline.map(|b| Arc::new(b.as_alpha_state(result.alpha_state)));
        let baseline = baseline.as_deref();

        let mut out = Image::new(result.w, result.h);
        out.alpha_state = result.alpha_state;
        // Sidecar passes such as DepthMap's Z channel are data, not colour;
        // a universal mask changes the visible RGBA result but not the pass.
        out.channels = result.channels.clone();
        let direct = baseline
            .map(|b| b.w == result.w && b.h == result.h)
            .unwrap_or(true);
        if direct {
            out.px
                .par_chunks_mut(out.w)
                .enumerate()
                .for_each(|(y, row)| {
                    let base = y * out.w;
                    for (x, p) in row.iter_mut().enumerate() {
                        let idx = base + x;
                        let k = mask_value(mask.px[idx], channel, invert);
                        let before = baseline
                            .map(|b| b.px[idx])
                            .unwrap_or([0.0; 4]);
                        *p = combine_mask(before, result.px[idx], k, combine);
                    }
                });
        } else {
            out.px
                .par_chunks_mut(out.w)
                .enumerate()
                .for_each(|(y, row)| {
                    for (x, p) in row.iter_mut().enumerate() {
                        let k = mask_value(
                            mask.get_transparent(x as isize, y as isize),
                            channel,
                            invert,
                        );
                        let before = baseline
                            .map(|b| b.get_transparent(x as isize, y as isize))
                            .unwrap_or([0.0; 4]);
                        *p = combine_mask(
                            before,
                            result.get_transparent(x as isize, y as isize),
                            k,
                            combine,
                        );
                    }
                });
        }
        Arc::new(out)
    }

    /// Blend a node's result against the image that would exist without it.
    /// Sources use a transparent baseline; multi-input nodes use their
    /// background, matching the universal Mask input semantics.
    fn apply_strength(
        &mut self,
        g: &Graph,
        n: &Node,
        result: &Arc<Image>,
        frame: i32,
        fmt: &Format,
    ) -> Arc<Image> {
        let strength = n
            .param("strength")
            .map(|p| p.value.as_f32())
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        if n.bypass || strength >= 0.999999 {
            // Identity strength is the common case; reuse the allocation
            // instead of deep-cloning the full frame.
            return Arc::clone(result);
        }
        let baseline_slot = effect_baseline_slot(n);
        let baseline = if n.kind.is_source() {
            None
        } else {
            self.slot(g, n, baseline_slot, frame, fmt)
        };
        let baseline = baseline.map(|b| Arc::new(b.as_alpha_state(result.alpha_state)));
        let mut out = Image::new(result.w, result.h);
        out.alpha_state = result.alpha_state;
        // Strength blends the visible image. Keep auxiliary passes alive and
        // blend any channel that exists on both sides so a faded DepthMap
        // still feeds a sensible Z to ZCompose and Defocus.
        for (key, values) in &result.channels {
            let before = baseline.as_ref().and_then(|b| b.channels.get(key));
            let blended: Vec<f32> = match before {
                Some(old) if old.len() == values.len() => values
                    .iter()
                    .zip(old.iter())
                    .map(|(a, b)| b + (a - b) * strength)
                    .collect(),
                _ => values.clone(),
            };
            out.channels.insert(key.clone(), blended);
        }
        out.px
            .par_chunks_mut(out.w)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, p) in row.iter_mut().enumerate() {
                    let before = baseline
                        .as_ref()
                        .map(|b| b.get_transparent(x as isize, y as isize))
                        .unwrap_or([0.0; 4]);
                    *p = ops::lerp4(before, result.get_transparent(x as isize, y as isize), strength);
                }
            });
        Arc::new(out)
    }

    fn blank(&self, fmt: &Format) -> Arc<Image> {
        Arc::new(Image::new(fmt.width as usize, fmt.height as usize))
    }

    fn eval(&mut self, g: &Graph, n: &Node, frame: i32, fmt: &Format) -> Arc<Image> {
        use NodeKind::*;
        if n.bypass {
            if let Some(img) = self.slot(g, n, 0, frame, fmt) {
                return img;
            }
            return self.blank(fmt);
        }
        let (pw, ph) = (fmt.width as usize, fmt.height as usize);

        match n.kind {
            FileIn => {
                let raw = n.t("path");
                if raw.trim().is_empty() {
                    return Arc::new(Image::missing(pw, ph));
                }
                let movie = video::is_video(&raw);
                // Movie paths must not be expanded as frame sequences; `#`
                // and `%04d` are ordinary characters in a clip filename.
                let path = file_in_path(n, frame);
                let premult = n.b("premult");
                let linear = n.e("space") == 1;
                let lower = path.to_ascii_lowercase();
                let target = self.analysis_target;
                let native_dims = if movie {
                    None
                } else if lower.ends_with(".dpx") {
                    dpx_io::dimensions(&path).ok()
                } else {
                    image::image_dimensions(&path).ok()
                };
                if let Some((w, h)) = native_dims {
                    self.source_sizes
                        .insert(path.clone(), (w as usize, h as usize));
                }

                // A File In with proxies enabled reads the small PNG during
                // interaction instead of opening the 8K original. Full renders
                // and headless exports never take this branch. The proxy is
                // resized to the same size the capped preview would have had,
                // so Transform offsets and masks stay aligned while editing.
                let proxy_divisor = if n.b("proxy")
                    && target.is_none()
                    && self.preview_scale < 1.0
                {
                    file_proxy::divisor_for_index(n.e("proxy_scale"))
                } else {
                    None
                };
                if let Some(divisor) = proxy_divisor {
                    let proxy = file_proxy::proxy_path(
                        Path::new(&path),
                        divisor,
                        &n.t("proxy_folder"),
                    );
                    if proxy.is_file() {
                        let proxy_text = proxy.to_string_lossy().into_owned();
                        let proxy_key = format!(
                            "proxy|{}|{}|{}",
                            proxy_text, premult, linear
                        );
                        let decoded = if let Some(img) = self.files.get(&proxy_key).cloned() {
                            self.touch_file(&proxy_key);
                            img
                        } else {
                            match load_image_scaled(&proxy_text, premult, linear, None) {
                                Ok(img) => {
                                    let bytes = image_bytes(&img);
                                    let arc = Arc::new(img);
                                    self.files.insert(proxy_key.clone(), arc.clone());
                                    self.files_order.push_back(proxy_key);
                                    self.files_bytes += bytes;
                                    self.trim_files();
                                    arc
                                }
                                Err(e) => {
                                    self.note(format!("FileIn proxy: {}: {}", proxy.display(), e));
                                    Arc::new(Image::missing(pw, ph))
                                }
                            }
                        };
                        let desired = native_dims
                            .and_then(|dims| {
                                self.file_decode_limit
                                    .and_then(|limit| proxy_dimensions(dims, limit))
                            })
                            .or_else(|| {
                                native_dims.map(|(w, h)| {
                                    (
                                        ((w as f32 * self.preview_scale).round() as u32).max(1),
                                        ((h as f32 * self.preview_scale).round() as u32).max(1),
                                    )
                                })
                            });
                        return match desired {
                            Some((w, h)) if w as usize != decoded.w || h as usize != decoded.h => {
                                Arc::new(decoded.resized(w as usize, h as usize))
                            }
                            _ => decoded,
                        };
                    }
                }

                // Interaction previews decode oversized stills at a bounded
                // size before converting to f32. Movies already seek at the
                // requested size, and EXR/HDR need their full float payload.
                let capped_preview = self.file_decode_limit.filter(|_| {
                    self.preview_scale < 1.0
                        && target.is_none()
                        && !movie
                        && !lower.ends_with(".exr")
                        && !lower.ends_with(".hdr")
                });
                let decoded_target = capped_preview
                    .zip(native_dims)
                    .and_then(|(limit, dims)| proxy_dimensions(dims, limit));
                let cap_tag = decoded_target
                    .map(|(w, h)| format!("|d{w}x{h}"))
                    .unwrap_or_default();
                let index = (frame - fmt.start).max(0) as usize;
                if target.is_some() && self.analysis_stream_node == Some(n.id) {
                    if self.analysis_source_dim.is_none() {
                        self.analysis_source_dim = self
                            .video_info(&path)
                            .map(|info| (info.width, info.height));
                    }
                    let ready = self
                        .analysis_stream
                        .as_ref()
                        .map(|s| s.matches(index))
                        .unwrap_or(false);
                    if ready {
                        let streamed = self.analysis_stream.as_mut().unwrap().next_image();
                        return match streamed {
                            Ok(img) => Arc::new(img),
                            Err(e) => {
                                self.note(format!("FileIn: {}: {}", path, e));
                                Arc::new(Image::missing(pw, ph))
                            }
                        };
                    }
                }
                let target_tag = target
                    .map(|(w, h)| format!("|a{}x{}", w, h))
                    .unwrap_or_default();
                let cache_key = if movie {
                    format!(
                        "{}|{}|{}|m{}{}",
                        path,
                        premult,
                        linear,
                        (frame - fmt.start).max(0),
                        target_tag
                    )
                } else {
                    format!("{}|{}|{}{}{}", path, premult, linear, target_tag, cap_tag)
                };
                if target.is_none() {
                    if let Some(img) = self.files.get(&cache_key).cloned() {
                        self.touch_file(&cache_key);
                        // Capped preview entries are already decoded at
                        // interaction size: resizing them again would halve
                        // the frame on every cache hit and make the viewer
                        // jump until the delayed full rebuild. Only
                        // full-resolution entries need the proxy resize.
                        return if decoded_target.is_some() {
                            img
                        } else {
                            self.file_frame_for_preview(&img)
                        };
                    }
                }
                // Playback and scrubbing hit `files` first. On a miss, ask
                // the sequential stream for a native-resolution frame before
                // falling back to a full rescan of the clip.
                let streamed = if movie && target.is_none() {
                    self.movie_playback_frame(&path, index, premult, linear)
                } else {
                    None
                };
                let loaded = if let Some(img) = streamed {
                    Ok(img)
                } else if movie {
                    if let Some((w, h)) = target {
                        let info = self.video_info(&path);
                        if self.analysis_source_dim.is_none() {
                            self.analysis_source_dim =
                                info.as_ref().map(|i| (i.width, i.height));
                        }
                        // Frame numbers belong to the clip, so the seek uses
                        // the clip's rate rather than the project's.
                        let clip_fps = info.map(|i| i.fps).unwrap_or(fmt.fps);
                        video::frame_scaled(
                            Path::new(&path),
                            index,
                            clip_fps,
                            w,
                            h,
                            premult,
                            linear,
                        )
                    } else {
                        video::frame(Path::new(&path), index, premult, linear)
                    }
                } else {
                    let loaded = load_image_scaled(&path, premult, linear, decoded_target);
                    if let Some((w, h)) = target {
                        loaded.map(|img| {
                            if self.analysis_source_dim.is_none() {
                                self.analysis_source_dim = Some((img.w, img.h));
                            }
                            img.resized(w, h)
                        })
                    } else {
                        loaded
                    }
                };
                match loaded {
                    Ok(img) => {
                        // Analysis frames are single-use proxies. Caching them
                        // would evict full-resolution viewer frames for no gain.
                        if target.is_some() {
                            return Arc::new(img);
                        }
                        let bytes = image_bytes(&img);
                        let arc = Arc::new(img);
                        self.files.insert(cache_key.clone(), arc.clone());
                        self.files_order.push_back(cache_key);
                        self.files_bytes += bytes;
                        self.trim_files();
                        // Keep the cache full-resolution, but hand interactive
                        // renders the same proxy scale as generated nodes.
                        // Cached frames take the same path above, so the first
                        // and every later proxy edit stay aligned. Capped
                        // previews are already at interaction size and must
                        // not be shrunk a second time.
                        if decoded_target.is_some() {
                            arc
                        } else {
                            self.file_frame_for_preview(&arc)
                        }
                    }
                    Err(e) => {
                        self.note(format!("FileIn: {}: {}", path, e));
                        Arc::new(Image::missing(pw, ph))
                    }
                }
            }
            Backdrop => self.blank(fmt),
            // 3D nodes are geometry, not pixels: ScanlineRender compiles them
            // into a scene. Evaluated on their own they must still produce
            // something sane, so a plane object, a scene hub and a 3D transform
            // pass their first input through, while cameras and lights render
            // empty. That keeps a half-built 3D branch from blacking out the
            // viewer while it is being wired.
            Camera3D | Projector3D | Light3D | Model3D | Material3D | Text3D | Particle3D => {
                self.blank(fmt)
            }
            Card3D | Scene3D | Transform3D => {
                self.slot(g, n, 0, frame, fmt).unwrap_or_else(|| self.blank(fmt))
            }
            ScanlineRender => {
                // The scene is a reading of the graph, not a separate world:
                // compile the upstream subgraph into cards, cameras, lights and
                // imported meshes, then rasterise. Output is scene-linear
                // premultiplied RGBA, so it goes through the same display chain
                // as every other node.
                let scene_root = n.inputs.first().copied().flatten();
                // 3D nodes are read as a subgraph, so bake keys and expressions
                // for every node before compiling. Reading the authored graph
                // here made animated cameras and transforms render their
                // static value even though 2D parameters animated correctly.
                let scene_graph = crate::script::eval_graph(g, fmt, frame as f32);
                // The renderer has one Scene socket only: the camera is the
                // CAM input of the 3D Scene hub feeding that socket.
                let camera_root = scene::scene_camera(&scene_graph, scene_root);
                let scene_aspect = fmt.width as f32 / fmt.height.max(1) as f32;
                let plan = scene::compile_with_aspect(
                    &scene_graph,
                    scene_root,
                    None,
                    Some(scene_aspect),
                );
                for warning in &plan.warnings {
                    self.note(format!("ScanlineRender {}: {}", n.name, warning));
                }
                self.load_volumes(&plan.volumes, frame);
                let background = n.c("background");
                let Some(camera) = plan.active_camera(camera_root) else {
                    return Arc::new(Image::filled(pw, ph, background));
                };
                // The projector's lens is baked into the compiled plan; only
                // its plate needs the renderer's graph and current frame.
                let mut projectors = Vec::new();
                if let Some(projector) = plan.active_projector().cloned() {
                    match projector.texture_source {
                        Some(src) => match self.render(g, src, frame, fmt) {
                            Some(texture) => projectors.push(scene::ProjectorInstance::new(
                                projector.camera,
                                Some(texture),
                                projector.opacity,
                            )),
                            None => self.note(format!(
                                "ScanlineRender {}: {} has no readable IMG plate",
                                n.name, projector.name
                            )),
                        },
                        None => self.note(format!(
                            "ScanlineRender {}: {} has no IMG input",
                            n.name, projector.name
                        )),
                    }
                }
                let mut cards = Vec::with_capacity(plan.cards.len());
                for card in &plan.cards {
                    let texture = if let Some(src) = card.texture_source {
                        self.render(g, src, frame, fmt)
                    } else {
                        card.text.as_ref().map(|style| Arc::new(scene::text_image(style)))
                    };
                    cards.push(scene::CardInstance {
                        world: card.world,
                        texture,
                        opacity: card.opacity,
                        tint: card.tint,
                        double_sided: card.double_sided,
                        additive: false,
                        depth_write: true,
                        subdiv_x: card.subdiv_x,
                        subdiv_y: card.subdiv_y,
                        bend: card.bend,
                    });
                }
                let mut meshes = Vec::with_capacity(plan.models.len());
                for model in &plan.models {
                    // Imported animation is sampled at the current frame. A
                    // static model returns its baked matrix for every part, so
                    // this costs one branch per part.
                    let time = model.model.time_for_frame(frame, fmt.fps);
                    for (index, part) in model.model.parts.iter().enumerate() {
                        let mut material =
                            model.material.clone().unwrap_or_else(|| part.material.clone());
                        // 3D Material is a data node, so the compiler can only
                        // carry its sockets as node ids. Resolve them here
                        // where the graph and current frame are available.
                        if let (Some(src), Some(disp)) =
                            (model.sources.height, material.displacement.as_mut())
                        {
                            if let Some(img) = self.render(g, src, frame, fmt) {
                                disp.height_texture = Some(img);
                            }
                        }
                        for (source, target) in [
                            (model.sources.color, &mut material.base_color_texture),
                            (model.sources.metal, &mut material.metallic_texture),
                            (model.sources.rough, &mut material.roughness_texture),
                            (model.sources.cutoff, &mut material.cutoff_texture),
                        ] {
                            let Some(src) = source else { continue };
                            if let Some(img) = self.render(g, src, frame, fmt) {
                                *target = Some(img);
                            }
                        }
                        meshes.push(scene::MeshInstance {
                            world: model.world * model.model.part_world(index, time),
                            mesh: Arc::new(part.mesh.clone()),
                            material,
                            node: model.node,
                            name: model.name.clone(),
                        });
                    }
                }
                // 3D Text on the mesh path arrives as a triangle mesh. A wired
                // 3D Material contributes node ids for its channels, so the
                // plates are resolved here, exactly like an imported model's.
                for text in &plan.texts {
                    let mut material = text.material.clone();
                    if let (Some(src), Some(disp)) =
                        (text.sources.height, material.displacement.as_mut())
                    {
                        if let Some(img) = self.render(g, src, frame, fmt) {
                            disp.height_texture = Some(img);
                        }
                    }
                    for (source, target) in [
                        (text.sources.color, &mut material.base_color_texture),
                        (text.sources.metal, &mut material.metallic_texture),
                        (text.sources.rough, &mut material.roughness_texture),
                        (text.sources.cutoff, &mut material.cutoff_texture),
                    ] {
                        let Some(src) = source else { continue };
                        if let Some(img) = self.render(g, src, frame, fmt) {
                            *target = Some(img);
                        }
                    }
                    meshes.push(scene::MeshInstance {
                        world: text.world,
                        mesh: text.mesh.clone(),
                        material,
                        node: text.node,
                        name: text.name.clone(),
                    });
                }
                // Deterministic particles replay from the nearest snapshot
                // with a fixed 1/fps step. They are emitted as ordinary card
                // instances so they share clipping, depth and premultiplied
                // compositing with every other object in the scene.
                let (right, up, forward) = camera.camera.basis();
                let particle_frame = frame - fmt.start;
                for emitter in &plan.emitters {
                    let sprite = if let Some(src) = emitter.texture_source {
                        self.render(g, src, frame, fmt)
                            .unwrap_or_else(|| Arc::new(scene::sprite_image(emitter.config.shape() as usize)))
                    } else {
                        Arc::new(scene::sprite_image(emitter.config.shape() as usize))
                    };
                    if self.particle_config != Some(emitter.config) {
                        self.particle_cpu.clear();
                        self.particle_config = Some(emitter.config);
                    }
                    let mut pool = vec![
                        scene::particle_system::Particle::zeroed();
                        emitter.config.max().min(scene::particle_system::MAX_PARTICLES)
                    ];
                    self.particle_cpu.simulate_into(
                        &emitter.config,
                        particle_frame.saturating_add(emitter.simulation_start),
                        fmt.fps,
                        &mut pool,
                    );
                    let mut sorted: Vec<(f32, scene::particle_system::Particle)> = pool
                        .into_iter()
                        .filter(|p| p.alive())
                        .map(|p| {
                            let position = emitter
                                .parent
                                .transform_point(scene::particle_system::scene_vec3(p.position()));
                            let distance = (position - camera.camera.translate).length();
                            (distance, p)
                        })
                        .collect();
                    sorted.sort_by(|a, b| b.0.total_cmp(&a.0));
                    for (_, p) in sorted {
                        let position = emitter
                            .parent
                            .transform_point(scene::particle_system::scene_vec3(p.position()));
                        let size = p.size() * emitter.scale;
                        let tint = p.tint();
                        let world = if emitter.motion_blur > 0.0 {
                            let velocity = scene::Vec3::new(
                                p.velocity_life[0],
                                p.velocity_life[1],
                                p.velocity_life[2],
                            );
                            let world_velocity = emitter.parent.transform_vector(velocity);
                            if emitter.face_camera {
                                scene::motion_blur_world(
                                    right,
                                    up,
                                    forward,
                                    position,
                                    size,
                                    p.shape[2],
                                    world_velocity,
                                    emitter.motion_blur,
                                )
                            } else {
                                let plane_right = emitter
                                    .parent
                                    .transform_vector(scene::Vec3::X)
                                    .normalized();
                                let plane_up = emitter
                                    .parent
                                    .transform_vector(scene::Vec3::Y)
                                    .normalized();
                                let plane_forward = plane_right.cross(plane_up) * -1.0;
                                scene::motion_blur_world(
                                    plane_right,
                                    plane_up,
                                    plane_forward,
                                    position,
                                    size,
                                    p.shape[2],
                                    world_velocity,
                                    emitter.motion_blur,
                                )
                            }
                        } else if emitter.face_camera {
                            scene::billboard_world_rotated(
                                right,
                                up,
                                position,
                                size,
                                p.shape[2],
                            )
                        } else {
                            scene::sprite_world_emitter(
                                emitter.parent,
                                position,
                                size,
                                p.shape[2],
                            )
                        };
                        cards.push(scene::CardInstance {
                            world,
                            texture: Some(sprite.clone()),
                            opacity: tint[3].clamp(0.0, 1.0),
                            tint: [tint[0], tint[1], tint[2]],
                            double_sided: true,
                            additive: emitter.blend_additive,
                            depth_write: false,
                            subdiv_x: 1,
                            subdiv_y: 1,
                            bend: scene::Bend::OFF,
                        });
                    }
                }
                let settings = scene::RasterSettings {
                    width: pw,
                    height: ph,
                    background,
                    samples: n.i("samples").clamp(1, 8) as u32,
                };
                // Deep sample emission needs the per-step camera distances of
                // the CPU raymarch; the GPU path only returns a flattened frame.
                let emit_deep = n.b("deep_samples");
                let max_deep_samples = n.i("max_samples").clamp(1, 1024) as usize;
                if emit_deep && n.i("backend") == 1 {
                    self.note(format!(
                        "ScanlineRender {}: deep samples use the CPU volume raymarch; using CPU for the scene",
                        n.name
                    ));
                }
                // GPU is opt-in: the CPU rasteriser stays the deterministic
                // reference and every old comp keeps its existing render.
                if n.i("backend") == 1 && !self.gpu_scene_tried {
                    self.gpu_scene_tried = true;
                    match scene::GpuRenderer::new() {
                        Ok(gpu) => self.gpu_scene = Some(gpu),
                        Err(error) => self.note(format!(
                            "ScanlineRender {}: GPU backend unavailable ({error}); using CPU",
                            n.name
                        )),
                    }
                }
                if n.i("backend") == 1 && !emit_deep {
                    // NanoVDB conversion is cheap, but only prepare the GPU
                    // volume buffers when a device actually exists.
                    let mut prepared: Vec<(
                        scene::GpuVolumeBuffer,
                        scene::VolumeShading,
                        bool,
                        scene::Mat4,
                    )> = Vec::new();
                    let mut use_gpu = self.gpu_scene.is_some();
                    if use_gpu {
                        for volume in &plan.volumes {
                            let path = volume_path(volume, frame);
                            let emission = if volume.emission_grid.trim().is_empty() {
                                None
                            } else {
                                Some(volume.emission_grid.as_str())
                            };
                            let shading = volume_shading(volume);
                            if shading.velocity_streaks > 0.0 {
                                self.note(format!(
                                    "ScanlineRender {}: velocity streaks on {} use the CPU volume raymarch; using CPU for the scene",
                                    n.name, volume.name
                                ));
                                use_gpu = false;
                                break;
                            }
                            match scene::build_gpu_volume(
                                Path::new(&path),
                                &volume.density_grid,
                                emission,
                                &shading,
                            ) {
                                Ok(data) => {
                                    let parent = volume.placement_transform(&data.source_transform, data.min, data.source_max);
                                    prepared.push((
                                        data,
                                        shading,
                                        emission.is_some(),
                                        parent,
                                    ));
                                }
                                Err(scene::GpuVolumeError::Empty) => continue,
                                Err(error @ scene::GpuVolumeError::FullResolutionRequired) => {
                                    self.note(format!(
                                        "VDB Final: {} keeps source voxels; rendered on CPU at full resolution",
                                        volume.name
                                    ));
                                    self.note(format!("ScanlineRender {}: GPU volume {} cannot render ({error}); using CPU for the scene", n.name, volume.name));
                                    use_gpu = false;
                                    break;
                                }
                                Err(error) => {
                                    self.note(format!("ScanlineRender {}: GPU volume {} cannot render ({error}); using CPU for the scene", n.name, volume.name));
                                    use_gpu = false;
                                    break;
                                }
                            }
                        }
                    }
                    let draws: Vec<scene::GpuVolumeDraw<'_>> = prepared
                        .iter()
                        .map(|(buffer, shading, has_emission, parent)| scene::GpuVolumeDraw {
                            buffer,
                            shading,
                            has_emission: *has_emission,
                            parent: *parent,
                        })
                        .collect();
                    let attempt = self.gpu_scene.as_ref().filter(|_| use_gpu).map(|gpu| {
                        gpu.render_projected_with_volumes(
                            &camera.camera,
                            &cards,
                            &meshes,
                            &plan.lights,
                            &projectors,
                            &draws,
                            &settings,
                        )
                    });
                    if let Some(result) = attempt {
                        match result {
                            Ok(image) => {
                                if !plan.volumes.is_empty() {
                                    let reduced = prepared.iter().any(|(b, _, _, _)| b.stride > 1);
                                    let detail = if reduced {
                                        let max_stride = prepared.iter().map(|(b, _, _, _)| b.stride).max().unwrap_or(1);
                                        format!("grid reduced {max_stride}x for preview")
                                    } else {
                                        "full grid resolution".to_string()
                                    };
                                    self.note(format!("VDB GPU completed; {} volume(s); {detail}; bakes {:?}", prepared.len(), prepared.iter().map(|(b, _, _, _)| (b.stride, b.dims, b.min, b.transform.voxel_size, b.density_unit)).collect::<Vec<_>>()));
                                }
                                return Arc::new(image);
                            }
                            Err(error) => self.note(format!(
                                "ScanlineRender {}: GPU render failed ({error}); using CPU",
                                n.name
                            )),
                        }
                    }
                }
                // Volumes are raymarched in scene-linear space, clipped at the
                // opaque geometry depth and lit by the scene lights, then
                // composited over the CPU pass. Translucent cards are sorted
                // against the volumes: cards in front of a volume are held back
                // and composited over it afterwards, while cards behind it stay
                // in the base pass so the volume layers over them.
                let occluders = scene::raster::build_occluders(&meshes);
                let mut fronts: Vec<scene::VolumeFront> = Vec::new();
                for volume in &plan.volumes {
                    let path = volume_path(volume, frame);
                    let Some(data) = self.volumes.get(Path::new(&path), frame) else {
                        continue;
                    };
                    if let Some(density) = data.grid(&volume.density_grid) {
                        fronts.push(scene::VolumeFront {
                            parent: volume.placement_transform(&density.transform, density.bbox_min, density.bbox_max),
                            translation: density.transform.translation,
                            voxel_size: density.transform.voxel_size,
                            bounds_min: [
                                density.bbox_min[0] as f32 - 0.5,
                                density.bbox_min[1] as f32 - 0.5,
                                density.bbox_min[2] as f32 - 0.5,
                            ],
                            bounds_max: [
                                density.bbox_max[0] as f32 + 0.5,
                                density.bbox_max[1] as f32 + 0.5,
                                density.bbox_max[2] as f32 + 0.5,
                            ],
                        });
                    }
                }
                let eye = camera.camera.position();
                let front: Vec<bool> = cards
                    .iter()
                    .map(|card| {
                        !card.depth_write
                            && scene::card_in_front_of_volumes(
                                eye,
                                card.world.transform_point(scene::Vec3::ZERO),
                                &fronts,
                            )
                    })
                    .collect();
                let base = scene::rasterise_projected_base(
                    &camera.camera,
                    &cards,
                    &meshes,
                    &plan.lights,
                    &projectors,
                    &settings,
                    &front,
                );
                let mut image = base.image.clone();
                // Seed the deep payload with the opaque/background base layer
                // at its camera distance (`INFINITY` for empty space). Volume
                // steps are clipped in front of opaque surfaces, so sorting all
                // samples by Z reproduces the flat composite exactly while
                // letting DeepMerge interleave other layers by true depth.
                let mut deep_pixels = emit_deep.then(|| {
                    base.image
                        .px
                        .iter()
                        .zip(&base.opaque)
                        .map(|(p, &z)| if p[3] > 1e-6 { vec![(z, *p)] } else { Vec::new() })
                        .collect::<Vec<_>>()
                });
                for volume in &plan.volumes {
                    let path = volume_path(volume, frame);
                    let Some(data) = self.volumes.get(Path::new(&path), frame) else {
                        continue;
                    };
                    let shading = volume_shading(volume);
                    let emission = if volume.emission_grid.trim().is_empty() {
                        None
                    } else {
                        Some(volume.emission_grid.as_str())
                    };
                    let parent = data
                        .grid(&volume.density_grid)
                        .map(|density| volume.placement_transform(&density.transform, density.bbox_min, density.bbox_max))
                        .unwrap_or(volume.parent);
                    let lighting = scene::VolumeLightContext {
                        lights: &plan.lights,
                        occluders: &occluders,
                        receiver: volume.node,
                    };
                    let (volume_image, volume_deep) = if emit_deep {
                        scene::raymarch_lit_deep(
                            &camera.camera,
                            &data,
                            &volume.density_grid,
                            emission,
                            &parent,
                            pw,
                            ph,
                            &shading,
                            Some(&lighting),
                            Some(&base.opaque),
                        )
                    } else {
                        (
                            scene::raymarch_lit(
                                &camera.camera,
                                &data,
                                &volume.density_grid,
                                emission,
                                &parent,
                                pw,
                                ph,
                                &shading,
                                Some(&lighting),
                                Some(&base.opaque),
                            ),
                            scene::VolumeDeepSamples::default(),
                        )
                    };
                    if let Some(dst) = deep_pixels.as_mut() {
                        for (pixel, samples) in dst.iter_mut().zip(volume_deep.pixels) {
                            pixel.extend(samples);
                        }
                    }
                    for (dst, src) in image.px.iter_mut().zip(volume_image.px.iter()) {
                        let keep = 1.0 - src[3];
                        for channel in 0..3 {
                            dst[channel] = src[channel] + dst[channel] * keep;
                        }
                        dst[3] = src[3] + dst[3] * keep;
                    }
                }
                let mut out = base.overlay_front_cards(&cards, &front, image);
                if let Some(dst) = deep_pixels.as_mut() {
                    // Front translucent cards are drawn over the volume; store
                    // their flattened layer at the nearest front-card centre
                    // distance, which is closer than every volume entry.
                    let front_layer = base.overlay_front_cards(&cards, &front, Image::new(pw, ph));
                    let front_z = front
                        .iter()
                        .enumerate()
                        .filter(|(_, &flag)| flag)
                        .map(|(i, _)| {
                            (cards[i].world.transform_point(scene::Vec3::ZERO) - eye).length()
                        })
                        .fold(f32::INFINITY, f32::min);
                    for (pixel, p) in dst.iter_mut().zip(&front_layer.px) {
                        if p[3] > 1e-6 {
                            pixel.push((front_z, *p));
                        }
                    }
                    let mut frame = deep::DeepFrame::new(pw, ph);
                    frame.counts.clear();
                    for pixel in dst {
                        frame.counts.push(pixel.len() as u32);
                        for (z, rgba) in pixel.drain(..) {
                            frame.z.push(z);
                            frame.rgba.push(rgba);
                        }
                    }
                    frame.sort_pixels_front_to_back();
                    let compressed = frame.compress(max_deep_samples);
                    out = out.with_deep(compressed);
                }
                Arc::new(out)
            }
            RaytraceRender => {
                // Path tracing reads the same 3D subgraph as ScanlineRender,
                // but only compiled Model3D meshes participate: cards,
                // particles and volumes stay on the scanline path.
                let scene_root = n.inputs.first().copied().flatten();
                let scene_graph = crate::script::eval_graph(g, fmt, frame as f32);
                let camera_root = scene::scene_camera(&scene_graph, scene_root);
                let scene_aspect = fmt.width as f32 / fmt.height.max(1) as f32;
                let plan = scene::compile_with_aspect(
                    &scene_graph,
                    scene_root,
                    None,
                    Some(scene_aspect),
                );
                for warning in &plan.warnings {
                    self.note(format!("RaytraceRender {}: {}", n.name, warning));
                }
                if plan.models.is_empty() {
                    self.note(format!(
                        "RaytraceRender {}: no Model3D meshes in the scene; path tracing geometry is empty",
                        n.name
                    ));
                }
                let Some(camera) = plan.active_camera(camera_root) else {
                    self.note(format!(
                        "RaytraceRender {}: no active camera in the scene",
                        n.name
                    ));
                    return Arc::new(Image::filled(pw, ph, [0.0, 0.0, 0.0, 1.0]));
                };

                if !self.gpu_scene_tried {
                    self.gpu_scene_tried = true;
                    match scene::GpuRenderer::new() {
                        Ok(gpu) => self.gpu_scene = Some(gpu),
                        Err(error) => self.note(format!(
                            "RaytraceRender {}: GPU device unavailable ({error})",
                            n.name
                        )),
                    }
                }
                let Some(gpu) = self.gpu_scene.as_ref() else {
                    return Arc::new(Image::filled(pw, ph, [0.0, 0.0, 0.0, 1.0]));
                };
                // Clone the handles so error notes can borrow `self` mutably.
                let device = gpu.device().clone();
                let queue = gpu.queue().clone();

                let rt_scene = RtSceneCpu::from_scene_plan(&plan);
                let prepared = rt_scene.prepare(BvhOptions::default());
                let environment = plan
                    .lights
                    .iter()
                    .find(|light| {
                        light.kind == scene::LightKind::Hdri && light.hdri_map.is_some()
                    })
                    .map(|light| {
                        RtHdriGpu::from_hdri(
                            light.hdri_map.as_ref().expect("checked above"),
                            light.intensity,
                            light.hdri_rotation,
                        )
                    });
                let gpu_camera =
                    RtCameraGpu::from_camera(&camera.camera, fmt.width, fmt.height, frame);
                let sequence = match n.e("sequence") {
                    0 => renderer_rt::SampleSequence::Pcg,
                    1 => renderer_rt::SampleSequence::Halton,
                    _ => renderer_rt::SampleSequence::Sobol,
                };
                let options = renderer_rt::RenderOptions {
                    max_spp: n.i("samples").clamp(1, 256) as u32,
                    samples_per_dispatch: 4,
                    tile_size: n.i("tile").clamp(16, 1024) as u32,
                    sample_sequence: sequence,
                };

                let mut tracer = match renderer_rt::PathTracer::new(
                    &device,
                    &queue,
                    &prepared,
                    environment.as_ref(),
                    fmt.width,
                    fmt.height,
                ) {
                    Ok(tracer) => tracer,
                    Err(error) => {
                        self.note(format!(
                            "RaytraceRender {}: path tracer setup failed ({error})",
                            n.name
                        ));
                        return Arc::new(Image::filled(pw, ph, [0.0, 0.0, 0.0, 1.0]));
                    }
                };
                if let Err(error) = tracer.begin(&gpu_camera, options, CancellationToken::default()) {
                    self.note(format!(
                        "RaytraceRender {}: render could not start ({error})",
                        n.name
                    ));
                    return Arc::new(Image::filled(pw, ph, [0.0, 0.0, 0.0, 1.0]));
                }
                loop {
                    match tracer.step() {
                        Ok(progress) if progress.finished() => break,
                        Ok(_) => {}
                        Err(error) => {
                            self.note(format!(
                                "RaytraceRender {}: path tracing stopped ({error})",
                                n.name
                            ));
                            return Arc::new(Image::filled(pw, ph, [0.0, 0.0, 0.0, 1.0]));
                        }
                    }
                }
                match tracer.result() {
                    Ok(outputs) => {
                        let aov = AovKind::from_index(n.e("aov"));
                        Arc::new(outputs.image(aov).clone())
                    }
                    Err(error) => {
                        self.note(format!(
                            "RaytraceRender {}: AOV readback failed ({error})",
                            n.name
                        ));
                        Arc::new(Image::filled(pw, ph, [0.0, 0.0, 0.0, 1.0]))
                    }
                }
            }
            FileOut | NodeKind::Null | Viewer => {
                self.slot(g, n, 0, frame, fmt).unwrap_or_else(|| self.blank(fmt))
            }
            Background => Arc::new(Image::filled(pw, ph, n.c("color"))),
            ColorWheel => Arc::new(ops::color_wheel(
                pw,
                ph,
                n.f("radius"),
                n.f("saturation"),
                n.f("rotate"),
                n.f("value"),
            )),
            Ramp => Arc::new(ops::ramp(
                pw,
                ph,
                n.c("color_a"),
                n.c("color_b"),
                n.v2("start"),
                n.v2("end"),
            )),
            Noise => Arc::new(ops::noise(
                pw,
                ph,
                n.f("scale"),
                n.i("octaves"),
                n.i("seed"),
                n.b("mono"),
            )),
            Checkerboard => Arc::new(channel_tools::checker(
                pw,
                ph,
                n.c("color_a"),
                n.c("color_b"),
                self.pf(n, "size"),
            )),
            DrawMask => Arc::new(ops::mask_shape(
                pw,
                ph,
                n.e("shape"),
                self.pf(n, "softness"),
                n.b("invert"),
                &n.points("points"),
            )),
            Roto => {
                let base = g.node(n.id).unwrap_or(n);
                let source_id = base.inputs.first().copied().flatten();
                let mut source = source_id.and_then(|id| self.render(g, id, frame, fmt));

                // The output format is an authored property of the Roto node,
                // not of the current comp format. Input follows the connected
                // plate so an 8K roto stays 8K inside a 2K comp; Custom scales
                // its Width/Height with the interaction proxy like Reformat.
                let format_mode = base.e("output_format");
                let (out_w, out_h) = match format_mode {
                    roto::OUTPUT_FORMAT_INPUT => source
                        .as_ref()
                        .map(|img| (img.w, img.h))
                        .unwrap_or((fmt.width.max(1) as usize, fmt.height.max(1) as usize)),
                    roto::OUTPUT_FORMAT_CUSTOM => (
                        self.pi(base, "output_width").max(1) as usize,
                        self.pi(base, "output_height").max(1) as usize,
                    ),
                    _ => (fmt.width.max(1) as usize, fmt.height.max(1) as usize),
                };
                if format_mode == roto::OUTPUT_FORMAT_CUSTOM {
                    source = source.map(|img| Arc::new(img.resized(out_w, out_h)));
                }
                let roto_fmt = Format {
                    width: out_w as u32,
                    height: out_h as u32,
                    ..fmt.clone()
                };

                // Clone/Reveal can read any frame of the Source clip. Cache one
                // image per distinct offset so a layered stroke stays cheap.
                let mut offset_sources = HashMap::new();
                let mut seen = HashSet::new();
                if let Some(id) = source_id {
                    for item in roto::decode(base) {
                        let needs_offset = item.time_offset != 0
                            && matches!(item.item_type, roto::ITEM_CLONE | roto::ITEM_REVEAL);
                        if needs_offset && seen.insert(item.time_offset) {
                            if let Some(img) = self.render(g, id, frame + item.time_offset, fmt) {
                                let img = if format_mode == roto::OUTPUT_FORMAT_CUSTOM {
                                    Arc::new(img.resized(out_w, out_h))
                                } else {
                                    img
                                };
                                offset_sources.insert(item.time_offset, img);
                            }
                        }
                    }
                }
                let tracker_map = if base.b("track_enable") {
                    roto_tracker_node(g, base)
                        .and_then(|t| tracker_motion_map(t, frame as f32, [out_w, out_h]))
                } else {
                    None
                };
                let ctx = roto::RotoRenderContext {
                    source: source.as_deref(),
                    offset_sources: &offset_sources,
                    tracker: tracker_map.as_ref(),
                    preview_scale: self.preview_scale,
                };
                Arc::new(roto::render(base, frame, &roto_fmt, &ctx))
            }
            RotoBrush => {
                let params = roto_brush::Params::from_node(n);
                let blank = self.blank(fmt);
                let source = self
                    .slot(g, n, 0, frame, fmt)
                    .unwrap_or_else(|| blank.clone());
                let mut reference = None;
                let mut cached_matte = None;
                if params.propagate && frame != params.propagate_source {
                    if let Some(id) = n.inputs.first().copied().flatten() {
                        reference = self.render(g, id, params.propagate_source, fmt);
                        let key = (
                            n.id,
                            params.propagate_source,
                            roto_brush::cache_signature(n, params.propagate_source),
                        );
                        if let Some(img) = self.roto_brush_cache.get(&key).cloned() {
                            cached_matte = Some(img);
                            self.touch_roto_brush_cache(key);
                        } else if let Some(reference_image) = reference.as_deref() {
                            let empty = roto_brush::RotoBrushContext {
                                reference_source: None,
                                reference_matte: None,
                            };
                            let matte = Arc::new(roto_brush::render(
                                n,
                                reference_image,
                                params.propagate_source,
                                fmt,
                                &empty,
                            ));
                            self.roto_brush_cache.insert(key.clone(), matte.clone());
                            self.roto_brush_cache_order.push_back(key);
                            while self.roto_brush_cache_order.len() > 32 {
                                if let Some(old) = self.roto_brush_cache_order.pop_front() {
                                    self.roto_brush_cache.remove(&old);
                                }
                            }
                            cached_matte = Some(matte);
                        }
                    }
                }
                let brush_ctx = roto_brush::RotoBrushContext {
                    reference_source: reference.as_deref(),
                    reference_matte: cached_matte.as_deref(),
                };
                Arc::new(roto_brush::render(n, source.as_ref(), frame, fmt, &brush_ctx))
            }
            Text => Arc::new(text::render(
                pw,
                ph,
                &n.t("text"),
                n.e("mode"),
                &n.t("font"),
                self.pf(n, "size"),
                self.pf(n, "spacing"),
                n.f("shear"),
                n.f("scale"),
                n.c("color"),
                n.v2("position"),
                frame,
                fmt.fps,
                n.i("frame_offset"),
                n.i("tc_start"),
                n.e("align"),
                n.b("bold"),
                n.b("underline"),
                self.pf(n, "line_spacing"),
            )),
            Switch => {
                let which = n
                    .param("which")
                    .map(|p| p.value_at_held(frame as f32).as_i32())
                    .unwrap_or(0)
                    .clamp(0, n.inputs.len().saturating_sub(1) as i32) as usize;
                self.slot(g, n, which, frame, fmt)
                    .unwrap_or_else(|| self.blank(fmt))
            }
            Cryptomatte => {
                let Some(path) = cryptomatte_path(g, n.id, frame) else {
                    return self.blank(fmt);
                };
                let sets = self.cryptomatte_sets_for(&path);
                if sets.is_empty() {
                    self.note(format!("Cryptomatte: no sets found in {}", path));
                    return Arc::new(Image::missing(pw, ph));
                }
                let wanted = n.t("set");
                let set = sets
                    .iter()
                    .find(|s| {
                        !wanted.trim().is_empty()
                            && (s.name == wanted || s.key == wanted || s.label() == wanted)
                    })
                    .unwrap_or(&sets[0]);
                let ids = exr_io::resolve_ids(set, &n.t("objects"));
                let combined = n.e("view_mode") == exr_io::CRYPTO_VIEW_COMBINED || ids.is_empty();
                let decoded = if combined {
                    exr_io::decode_combined(&path, set)
                } else {
                    exr_io::decode_matte(&path, set, &ids)
                };
                match decoded {
                    Ok(mut matte) => {
                        if matte.w != pw || matte.h != ph {
                            matte = matte.resized(pw, ph);
                        }
                        if !combined {
                            shape_matte(&mut matte, n.f("gain"), n.f("threshold"), n.b("invert"));
                        }
                        Arc::new(matte)
                    }
                    Err(e) => {
                        self.note(format!("Cryptomatte {}: {}", path, e));
                        Arc::new(Image::missing(pw, ph))
                    }
                }
            }
            FrameHold => {
                let first = n.i("frame");
                let increment = n.i("increment");
                let source_frame = if increment == 0 {
                    first
                } else {
                    let delta = frame - first;
                    let steps = delta / increment;
                    first + steps * increment
                };
                let source = n.inputs.first().copied().flatten();
                source
                    .and_then(|id| self.render(g, id, source_frame, fmt))
                    .unwrap_or_else(|| self.blank(fmt))
            }
            ContactSheet => {
                let mut tiles = Vec::new();
                let mut labels = Vec::new();
                for (id, f, label) in contact_sheet_tiles(&n, frame, g) {
                    if let Some(img) = self.render(g, id, f, fmt) {
                        tiles.push((*img).clone());
                        labels.push(label);
                    }
                }
                Arc::new(contact_sheet_finish(&n, &tiles, &labels))
            }
            Retime => {
                let original = g.node(n.id);
                let start = fmt.start.min(fmt.end);
                let end = fmt.start.max(fmt.end);
                let span = (end - start).max(1) as f32;
                let speed_at = |f: i32| -> f32 {
                    original
                        .map(|o| crate::script::eval_node(o, g, fmt, f as f32).f("speed"))
                        .unwrap_or_else(|| n.f("speed"))
                };
                let mut source_time = start as f32;
                if frame > start {
                    for f in start..frame {
                        source_time += speed_at(f);
                    }
                } else if frame < start {
                    for f in frame..start {
                        source_time -= speed_at(f);
                    }
                }
                let normalized = ((source_time - start as f32) / span).clamp(0.0, 1.0);
                let warped = retime_warp_value(&n.points("warp"), normalized);
                let mut time = start as f32 + warped * span;
                if n.b("reverse") {
                    time = (start + end) as f32 - time;
                }
                let lo = time.floor() as i32;
                let hi = time.ceil() as i32;
                let a = self
                    .slot(g, n, 0, lo, fmt)
                    .unwrap_or_else(|| self.blank(fmt));
                let b = if hi == lo {
                    a.clone()
                } else {
                    let next = self
                        .slot(g, n, 0, hi, fmt)
                        .unwrap_or_else(|| self.blank(fmt));
                    if next.w == a.w && next.h == a.h {
                        next
                    } else {
                        Arc::new((*next).resized(a.w, a.h))
                    }
                };
                let mut out = Image::new(a.w, a.h);
                let factor = if hi == lo { 0.0 } else { time - lo as f32 };
                if n.e("filter") == 2 && factor > 0.0 {
                    out.px
                        .par_iter_mut()
                        .enumerate()
                        .for_each(|(index, dst)| *dst = ops::lerp4(a.px[index], b.px[index], factor));
                } else {
                    out.px.copy_from_slice(&a.px);
                }
                Arc::new(out)
            }
            EdgeDetect => Arc::new(filter_ops::edge_detect(
                &self
                    .slot(g, n, 0, frame, fmt)
                    .unwrap_or_else(|| self.blank(fmt)),
                n.e("filter"),
                n.e("multi_channel"),
                self.pf(n, "blur_size"),
                self.pf(n, "erode_size"),
                n.b("nms"),
                n.b("premult"),
                n.f("mix"),
            )),
            DepthMap => {
                let src = self
                    .slot(g, n, 0, frame, fmt)
                    .unwrap_or_else(|| self.blank(fmt));
                let params = depth_map::DepthParams {
                    working_size: (n.i("size").max(14) as usize).min(2048),
                    invert: n.b("invert"),
                    normalize: n.b("normalize"),
                    smooth: (n.f("smooth").max(0.0) as usize).min(16),
                    cache: n.b("cache"),
                    finish: depth_map::DepthFinish {
                        adjust_levels: n.b("adjust_levels"),
                        near_limit: n.f("near_limit"),
                        gamma: n.f("gamma"),
                        postprocessing: n.b("postprocessing"),
                        edge_blur: n.f("edge_blur"),
                        contract_expand: n.f("contract_expand"),
                    },
                };
                let model = n.t("model");
                let runtime = n.t("runtime");
                let provider = depth_map::provider_for(n);
                let method = n
                    .e("method")
                    .min(procedural_depth::PROCEDURAL_METHOD_OPTIONS.len() - 1);
                let detail = n.f("detail");
                let mut owned_neighbour: Option<Arc<Image>> = None;
                if provider == depth_map::DEPTH_PROVIDER_PROCEDURAL
                    && method == procedural_depth::METHOD_MOTION
                {
                    let neighbour_frame = (frame - 1).clamp(fmt.start, fmt.end);
                    if neighbour_frame != frame {
                        owned_neighbour = self.slot(g, n, 0, neighbour_frame, fmt);
                    }
                }
                let neighbours: Vec<Option<&Image>> = vec![owned_neighbour.as_deref()];
                let depth = match self.depth.estimate(
                    &src,
                    &neighbours,
                    n.id,
                    frame,
                    &model,
                    &runtime,
                    params,
                    provider,
                    method,
                    detail,
                ) {
                    Ok(depth) => depth,
                    Err(e) => {
                        let message = format!("DepthMap: {e}");
                        if !self.log.iter().any(|line| line == &message) {
                            self.note(message);
                        }
                        vec![0.0; src.w * src.h]
                    }
                };
                Arc::new(depth_map::apply(
                    &src,
                    &depth,
                    n.e("output"),
                    n.b("write_z"),
                    n.f("mix"),
                ))
            }
            NormalMap => {
                let src = self
                    .slot(g, n, 0, frame, fmt)
                    .unwrap_or_else(|| self.blank(fmt));
                let params = normal_map::NormalParams {
                    method: n.e("method"),
                    source: n.e("source"),
                    strength: n.f("normal_strength"),
                    detail: n.f("detail"),
                    blur: n.f("blur"),
                    sharpen: n.f("sharpen"),
                    black: n.f("black_level"),
                    white: n.f("white_level"),
                    gamma: n.f("gamma"),
                    invert_y: n.b("invert_y"),
                    invert_height: n.b("invert_height"),
                    wrap: n.e("wrap"),
                    write_height: n.b("write_height"),
                    mix: n.f("mix"),
                };
                Arc::new(normal_map::render(&src, &params))
            }
            Relight2D => {
                let src = self
                    .slot(g, n, 0, frame, fmt)
                    .unwrap_or_else(|| self.blank(fmt));
                let normal = self.slot(g, n, 1, frame, fmt);
                let z = self.slot(g, n, 2, frame, fmt);
                let params = relight::RelightParams {
                    light_x: n.f("light_x"),
                    light_y: n.f("light_y"),
                    light_height: n.f("light_height"),
                    light_color: n.c("light_color"),
                    diffuse: n.f("diffuse"),
                    exposure: n.f("exposure"),
                    specular: n.f("specular"),
                    shininess: n.f("shininess"),
                    directx: n.b("invert_y"),
                    normal_strength: n.f("normal_strength"),
                    depth_source: n.e("depth_source"),
                    depth_influence: n.f("depth_influence"),
                    mix: n.f("mix"),
                };
                Arc::new(relight::render(
                    &src,
                    normal.as_deref(),
                    z.as_deref(),
                    &params,
                ))
            }
            Relight3D => {
                let src = self
                    .slot(g, n, 0, frame, fmt)
                    .unwrap_or_else(|| self.blank(fmt));
                let normal = self.slot(g, n, 2, frame, fmt);
                let z = self.slot(g, n, 3, frame, fmt);
                let position = self.slot(g, n, 4, frame, fmt);
                let (camera, warning) = relight3d_camera(g, n, frame, fmt);
                if let Some(message) = warning {
                    self.note(format!("Relight3D {}: {}", n.name, message));
                }
                let aspect = fmt.width as f32 / fmt.height.max(1) as f32;
                let params = relight3d::params_from_node(n, camera, aspect);
                Arc::new(relight3d::render(
                    &src,
                    normal.as_deref(),
                    z.as_deref(),
                    position.as_deref(),
                    &params,
                ))
            }
            Degrain => {
                let src = self
                    .slot(g, n, 0, frame, fmt)
                    .unwrap_or_else(|| self.blank(fmt));
                let params = degrain::DegrainParams {
                    method: n.e("method"),
                    temporal_frames: n.i("temporal_frames").clamp(0, 3) as usize,
                    temporal_amount: n.f("temporal_amount"),
                    spatial_amount: n.f("spatial_amount"),
                    spatial_radius: n.f("spatial_radius"),
                    motion_threshold: n.f("motion_threshold"),
                    edge_threshold: n.f("edge_threshold"),
                    mix: n.f("mix"),
                    profile_gain: n.f_or("profile_gain", 1.0),
                    chroma_amount: n.f_or("chroma_amount", 0.55),
                    flicker_amount: n.f_or("flicker_amount", 0.25),
                    sharpen_amount: n.f_or("sharpen_amount", 0.0),
                };
                let mut owned_neighbours: Vec<Option<Arc<Image>>> = Vec::new();
                if params.method != 2 && params.temporal_frames > 0 {
                    let radius = params.temporal_frames.clamp(0, 3) as i32;
                    for offset in -radius..=radius {
                        if offset == 0 {
                            continue;
                        }
                        let neighbour_frame = (frame + offset).clamp(fmt.start, fmt.end);
                        owned_neighbours.push(if neighbour_frame == frame {
                            None
                        } else {
                            self.slot(g, n, 0, neighbour_frame, fmt)
                        });
                    }
                }
                let neighbours: Vec<Option<&Image>> = owned_neighbours
                    .iter()
                    .map(|img| img.as_deref())
                    .collect();
                Arc::new(degrain::render(&src, &neighbours, &params))
            }
            Precomp => Arc::new(self.render_precomp(n, frame, fmt)),
            Custools => Arc::new(self.render_custools(g, n, frame, fmt)),
            Ofx => {
                let id = n.t("plugin");
                if id.trim().is_empty() {
                    self.note("OFX: no plugin selected");
                    return Arc::new(Image::missing(pw, ph));
                }
                let Some(plugin) = ofx::find_plugin(&id) else {
                    let msg = if ofx::is_suppressed_ofx_plugin(&id) {
                        format!("OFX: plugin '{}' is not supported in Noda", id)
                    } else {
                        format!("OFX: plugin '{}' is not installed", id)
                    };
                    self.note(msg);
                    return Arc::new(Image::missing(pw, ph));
                };
                let desc = match ofx::plugin_descriptor(&id) {
                    Ok(d) => d,
                    Err(e) => {
                        self.note(format!("OFX {}: {}", id, e));
                        return Arc::new(Image::missing(pw, ph));
                    }
                };
                let output_clip = openfx::sys::image_effect::kOfxImageEffectOutputClipName
                    .to_str()
                    .unwrap();
                let source_clip = desc
                    .clips
                    .iter()
                    .find(|c| c.as_str() != output_clip && c.as_str() != "Mask")
                    .cloned()
                    .unwrap_or_else(|| "Source".into());
                let source = self.slot(g, n, 0, frame, fmt);
                let has_mask_clip = desc.clips.iter().any(|c| c == "Mask");
                let raw_mask = if has_mask_clip {
                    self.slot(g, n, n.kind.mask_slot(), frame, fmt)
                } else {
                    None
                };
                // The plugin owns the Mask clip, so apply the universal
                // channel/invert controls before handing it over.
                let mask = raw_mask.map(|m| {
                    Arc::new(shaped_mask(
                        &m,
                        n.e("mask_channel"),
                        n.b("mask_invert"),
                    ))
                });
                let mut inputs: Vec<(&str, &Image)> = Vec::new();
                if let Some(img) = source.as_deref() {
                    inputs.push((source_clip.as_str(), img));
                }
                if let Some(img) = mask.as_deref() {
                    inputs.push(("Mask", img));
                }
                let mut values: Vec<(&str, OfxValue)> = Vec::new();
                for p in &desc.params {
                    let key = format!("{}{}", ofx::OFX_PARAM_PREFIX, p.name);
                    if let Some(param) = n.param(&key) {
                        values.push((p.name.as_str(), ofx::value_for_param(param, p)));
                    }
                }
                match ofx::render(
                    &plugin,
                    &inputs,
                    &values,
                    pw,
                    ph,
                    frame as f64,
                    fmt.fps as f64,
                ) {
                    Ok(img) => Arc::new(img),
                    Err(e) => {
                        self.note(format!("OFX {}: {}", id, e));
                        Arc::new(Image::missing(pw, ph))
                    }
                }
            }
            _ => {
                let a = self.slot(g, n, 0, frame, fmt);
                if !n.kind.is_deep_aware() && a.as_ref().is_some_and(|img| img.deep.is_some()) {
                    self.note(format!(
                        "Deep: {} does not support deep samples; using the flattened image",
                        n.kind.class_name()
                    ));
                }
                match n.kind {
                    Merge => {
                        let fg = a.unwrap_or_else(|| self.blank(fmt));
                        let bg = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        if fg.deep.is_none() && bg.deep.is_some() {
                            self.note(
                                "Deep: Merge does not support deep samples; using the flattened image",
                            );
                        }
                        Arc::new(ops::merge(&fg, &bg, n.f("opacity"), n.e("mode")))
                    }
                    DeepMerge => {
                        let fg = a.unwrap_or_else(|| self.blank(fmt));
                        let bg = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        let result = deep_ops::deep_merge(
                            &fg,
                            &bg,
                            n.f("opacity"),
                            n.b("holdout"),
                            n.b("reverse"),
                            n.i("max_samples").clamp(1, 1024) as usize,
                        );
                        match result {
                            Ok(img) => Arc::new(img),
                            Err(e) => {
                                self.note(format!("DeepMerge: {e}"));
                                self.blank(fmt)
                            }
                        }
                    }
                    DeepHoldout => {
                        let fg = a.unwrap_or_else(|| self.blank(fmt));
                        let hold = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        let result = deep_ops::deep_holdout(
                            &fg,
                            &hold,
                            n.i("max_samples").clamp(1, 1024) as usize,
                        );
                        match result {
                            Ok(img) => Arc::new(img),
                            Err(e) => {
                                self.note(format!("DeepHoldout: {e}"));
                                self.blank(fmt)
                            }
                        }
                    }
                    MultiMerge => {
                        // Slot 0 is BG. Each FG owns a paired Mask slot, then
                        // merges over the running result with its own Blend
                        // and Opacity knobs. There is no universal Mask here.
                        let bg = a.unwrap_or_else(|| self.blank(fmt));
                        let mut result = (*bg).clone();
                        for index in 0..multimerge_foreground_count(n.inputs.len()) {
                            let fg_slot = multimerge_fg_slot(index);
                            let mut fg = self
                                .slot(g, n, fg_slot, frame, fmt)
                                .unwrap_or_else(|| self.blank(fmt));
                            let mask_slot = multimerge_fg_mask_slot(index);
                            if let Some(mask_id) = n.inputs.get(mask_slot).copied().flatten() {
                                let mask_fmt = Format {
                                    width: fg.w.max(1) as u32,
                                    height: fg.h.max(1) as u32,
                                    fps: fmt.fps,
                                    start: fmt.start,
                                    end: fmt.end,
                                };
                                if let Some(mask) = self.render(g, mask_id, frame, &mask_fmt) {
                                    let mask = if mask.w == fg.w && mask.h == fg.h {
                                        mask
                                    } else {
                                        Arc::new(mask.resized(fg.w, fg.h))
                                    };
                                    let channel = n.e(&multimerge_mask_channel_key(index));
                                    let invert = n.b(&multimerge_mask_invert_key(index));
                                    let mut masked = (*fg).clone();
                                    masked
                                        .px
                                        .par_iter_mut()
                                        .zip(mask.px.par_iter())
                                        .for_each(|(pixel, matte)| {
                                            let k = mask_value(*matte, channel, invert);
                                            for c in 0..4 {
                                                pixel[c] *= k;
                                            }
                                        });
                                    fg = Arc::new(masked);
                                }
                            }
                            result = ops::merge(
                                &fg,
                                &result,
                                n.f(&multimerge_opacity_key(index)),
                                n.e(&multimerge_blend_key(index)),
                            );
                        }
                        Arc::new(result)
                    }
                    KeyMix => {
                        let aa = a.unwrap_or_else(|| self.blank(fmt));
                        let bb = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        let m = self.slot(g, n, 2, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        Arc::new(ops::key_mix(&aa, &bb, &m, n.f("mix")))
                    }
                    ZCompose => {
                        let fg = a.unwrap_or_else(|| self.blank(fmt));
                        let bg = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        if fg.deep.is_some() || bg.deep.is_some() {
                            match deep_ops::deep_z_compose(
                                &fg,
                                &bg,
                                n.e("depth"),
                                n.b("reverse"),
                                self.pf(n, "softness"),
                                n.f("mix"),
                                n.i("max_samples").clamp(1, 1024) as usize,
                            ) {
                                Ok(img) => Arc::new(img),
                                Err(e) => {
                                    self.note(format!("ZCompose: {e}"));
                                    self.blank(fmt)
                                }
                            }
                        } else {
                            Arc::new(ops::z_compose(
                                &fg,
                                &bg,
                                n.e("depth"),
                                n.b("reverse"),
                                self.pf(n, "softness"),
                                n.f("mix"),
                            ))
                        }
                    }
                    Lightwrap => {
                        let fg = a.unwrap_or_else(|| self.blank(fmt));
                        let bg = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        Arc::new(ops::lightwrap(
                            &fg,
                            &bg,
                            self.pf(n, "size"),
                            self.pf(n, "spread"),
                            self.pf(n, "softness"),
                            n.f("gain"),
                            n.f("mix"),
                            n.e("mode") == 1,
                        ))
                    }
                    ChannelsManager => {
                        let aa = a.unwrap_or_else(|| self.blank(fmt));
                        // Natron's filter context aliases the optional B clip
                        // to A. Do the same so a single connected input still
                        // passes through with the B.Color.* defaults.
                        let bb = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| aa.clone());
                        Arc::new(channels_manager::render_with_uv_mapping(
                            &aa,
                            &bb,
                            &[
                                n.t("channel_r"),
                                n.t("channel_g"),
                                n.t("channel_b"),
                                n.t("channel_a"),
                            ],
                            n.e("components"),
                            n.e("alpha_state"),
                            &n.t("output_layer"),
                            channels_manager::UvMapping::from_index(n.e("uv_mapping")),
                        ))
                    }
                    IDistort => {
                        let src = a.unwrap_or_else(|| self.blank(fmt));
                        let uv = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        Arc::new(uv_warp::i_distort(
                            &src,
                            &uv,
                            n.e("channel_u"),
                            n.e("channel_v"),
                            n.e("channel_a"),
                            n.b("unpremult_uv"),
                            n.v2("uv_offset"),
                            n.v2("uv_scale"),
                            n.e("filter"),
                            n.b("clamp"),
                            n.b("black_outside"),
                            n.b("unpremult"),
                            n.f("mix"),
                        ))
                    }
                    STMap => {
                        let uv = self.slot(g, n, 0, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        let src = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        Arc::new(uv_warp::stmap(
                            &src,
                            &uv,
                            n.e("channel_u"),
                            n.e("channel_v"),
                            n.e("channel_a"),
                            n.b("unpremult_uv"),
                            n.v2("uv_offset"),
                            n.v2("uv_scale"),
                            n.e("v_origin"),
                            n.e("wrap_u"),
                            n.e("wrap_v"),
                            n.e("filter"),
                            n.b("clamp"),
                            n.b("black_outside"),
                            n.b("unpremult"),
                            n.f("mix"),
                        ))
                    }
                    GridWarp => {
                        let src = a.unwrap_or_else(|| self.blank(fmt));
                        let points: Vec<[f32; 2]> =
                            n.points("points").iter().map(|p| p.pos).collect();
                        Arc::new(warp::grid_warp(
                            &src,
                            &points,
                            n.i("columns") as usize,
                            n.i("rows") as usize,
                            n.b("clamp"),
                            n.f("mix"),
                        ))
                    }
                    Deform => {
                        let src = a.unwrap_or_else(|| self.blank(fmt));
                        let uv = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        let mode = n.e("deformer").min(3);
                        let result = match mode {
                            0 => warp::heat_distortion(
                                &src,
                                self.pf(n, "heat_amplitude"),
                                self.pf(n, "heat_scale"),
                                n.i("heat_octaves"),
                                n.i("heat_seed"),
                                n.f("heat_evolution"),
                                frame,
                                n.e("heat_direction"),
                                n.b("clamp"),
                                n.f("mix"),
                            ),
                            1 => uv_warp::i_distort(
                                &src,
                                &uv,
                                n.e("channel_u"),
                                n.e("channel_v"),
                                n.e("channel_a"),
                                n.b("unpremult_uv"),
                                n.v2("uv_offset"),
                                n.v2("uv_scale"),
                                n.e("filter"),
                                n.b("clamp"),
                                n.b("black_outside"),
                                n.b("unpremult"),
                                n.f("mix"),
                            ),
                            2 => deform::wobble(
                                &src,
                                n.f("jaggedness"),
                                n.f("phase"),
                                n.f("x_scale"),
                                n.f("y_scale"),
                                n.i("random_seed"),
                                n.f("wobble_strength"),
                                n.f("wobble_amount"),
                                n.f("wobble_speed"),
                                frame,
                                n.b("clamp"),
                                n.f("mix"),
                            ),
                            _ => deform::wave(
                                &src,
                                n.f("wave_amplitude"),
                                n.f("wave_cycles"),
                                n.f("wave_speed"),
                                n.f("wave_phase"),
                                n.e("wave_shape"),
                                n.e("wave_axis"),
                                n.v2("wave_center"),
                                n.f("wave_width"),
                                frame,
                                n.b("clamp"),
                                n.f("mix"),
                            ),
                        };
                        Arc::new(result)
                    }
                    HeatDistortion => {
                        let src = a.unwrap_or_else(|| self.blank(fmt));
                        Arc::new(warp::heat_distortion(
                            &src,
                            self.pf(n, "amplitude"),
                            self.pf(n, "scale"),
                            n.i("octaves"),
                            n.i("seed"),
                            n.f("evolution"),
                            frame,
                            n.e("direction"),
                            n.b("clamp"),
                            n.f("mix"),
                        ))
                    }
                    LensDistorsion => {
                        let src = a.unwrap_or_else(|| self.blank(fmt));
                        Arc::new(lens::lens_distortion(
                            &src,
                            lens::LensDistortionParams {
                                lens: lens::LensParams {
                                    k1: n.f("k1"),
                                    k2: n.f("k2"),
                                    center: n.v2("center"),
                                    squeeze: n.f("squeeze"),
                                    asymmetric: n.v2("asymmetric"),
                                },
                                direction: n.e("direction"),
                                output_mode: n.e("output_mode"),
                                filter: n.e("filter"),
                                black_outside: n.b("black_outside"),
                                mix: n.f("mix"),
                            },
                        ))
                    }
                    SpeckColor => {
                        let src = a.unwrap_or_else(|| self.blank(fmt));
                        let inside = self.slot(g, n, 1, frame, fmt);
                        let params = keying::SpeckColorParams {
                            screen: match n.e("screenType") {
                                0 => keying::SpeckScreen::Green,
                                _ => keying::SpeckScreen::Blue,
                            },
                            size: n.f("size"),
                            darks: n.c("off"),
                            lights: n.c("mult"),
                            erode: n.f("erode"),
                            patch_black: n.f("multi"),
                            filter: n.b("filt"),
                            level: n.f("level"),
                        };
                        Arc::new(keying::speck_color(&src, inside.as_deref(), &params))
                    }
                    Speck => {
                        let aa = a.unwrap_or_else(|| self.blank(fmt));
                        let pfg = self.slot(g, n, 1, frame, fmt);
                        let screen_type = n.e("screenType");
                        let screen_color = n.c("color");
                        // PIK's Pick mode uses the Screen Colour parameter as
                        // the screen reference and ignores the C clip. Using
                        // the clean plate there collapses the key whenever the
                        // plate is nearly identical to the source, as in a
                        // still clean frame against a moving shot.
                        let clean = if screen_type == keying::SPECK_SCREEN_PICK {
                            Some(Arc::new(
                                Image::filled(aa.w, aa.h, screen_color)
                                    .with_alpha_state(aa.alpha_state),
                            ))
                        } else {
                            self.slot(g, n, 2, frame, fmt)
                        };
                        let bg = self.slot(g, n, 3, frame, fmt);
                        let inside = self.slot(g, n, 4, frame, fmt);
                        let outside = self.slot(g, n, 5, frame, fmt);
                        let screen = match screen_type {
                            0 => keying::SpeckScreen::Green,
                            1 => keying::SpeckScreen::Blue,
                            _ => keying::SpeckScreen::from_pick(screen_color),
                        };
                        let params = keying::SpeckParams {
                            screen,
                            screen_color,
                            no_key: n.b("noKey"),
                            red_weight: n.f("redWeight"),
                            complement_weight: n.f("blueGreenWeight"),
                            alpha_bias: n.c("alphaBias"),
                            despill_bias: n.c("despillBias"),
                            use_alpha_bias_for_despill: n.b("despillBiasIsAlphaBias"),
                            screen_subtraction: n.b("ss"),
                            clamp_alpha: n.b("clampAlpha"),
                            clip_black: n.f("screenClipMin"),
                            clip_white: n.f("screenClipMax"),
                            screen_replace: keying::SpeckReplace::from_index(n.e("screenReplace")),
                            screen_replace_color: n.c("screenReplaceColor"),
                            source_alpha: keying::SpeckSourceAlpha::from_index(
                                n.e("sourceAlphaHandling"),
                            ),
                            inside_replace: keying::SpeckReplace::from_index(n.e("insideReplace")),
                            inside_replace_color: n.c("insideReplaceColor"),
                            use_bg_luma: n.b("ubl"),
                            use_bg_chroma: n.b("ubc"),
                            colorspace: n.e("colorspace"),
                            output: keying::SpeckOutput::from_index(n.e("show")),
                        };
                        Arc::new(keying::speck_key(
                            &aa,
                            pfg.as_deref(),
                            clean.as_deref(),
                            bg.as_deref(),
                            inside.as_deref(),
                            outside.as_deref(),
                            &params,
                        ))
                    }
                    DiffKey => {
                        let aa = a.unwrap_or_else(|| self.blank(fmt));
                        let bb = self.slot(g, n, 1, frame, fmt).unwrap_or_else(|| self.blank(fmt));
                        Arc::new(ops::diff_key(
                            &aa,
                            &bb,
                            n.f("gain"),
                            n.b("invert"),
                            n.b("premult"),
                        ))
                    }
                    _ => {
                        let Some(img) = a else {
                            return self.blank(fmt);
                        };
                        match n.kind {
                            DeepToFlat => match deep_ops::deep_to_flat(&img) {
                                Ok(out) => Arc::new(out),
                                Err(e) => {
                                    self.note(format!("DeepToFlat: {e}"));
                                    self.blank(fmt)
                                }
                            },
                            DeepFromFlat => {
                                match deep_ops::deep_from_flat(
                                    &img,
                                    n.f("default_z"),
                                    n.i("max_samples").clamp(1, 1024) as usize,
                                ) {
                                    Ok(out) => Arc::new(out),
                                    Err(e) => {
                                        self.note(format!("DeepFromFlat: {e}"));
                                        self.blank(fmt)
                                    }
                                }
                            }
                            DeepCompress => {
                                let mode = if n.e("mode") == 1 {
                                    deep_ops::DeepCompressMode::Nearest
                                } else {
                                    deep_ops::DeepCompressMode::MergeTail
                                };
                                match deep_ops::deep_compress(
                                    &img,
                                    n.i("max_samples").clamp(1, 1024) as usize,
                                    mode,
                                ) {
                                    Ok(out) => Arc::new(out),
                                    Err(e) => {
                                        self.note(format!("DeepCompress: {e}"));
                                        self.blank(fmt)
                                    }
                                }
                            }
                            DeepTransform => {
                                match deep_ops::deep_transform(
                                    &img,
                                    self.pf(n, "x"),
                                    self.pf(n, "y"),
                                    n.param("scale_x")
                                        .map(|p| p.value.as_f32())
                                        .unwrap_or(1.0),
                                    n.param("scale_y")
                                        .map(|p| p.value.as_f32())
                                        .unwrap_or(1.0),
                                    n.f("angle"),
                                    n.f("center_x"),
                                    n.f("center_y"),
                                    n.b("wrap"),
                                    n.f("z_offset"),
                                    n.i("max_samples").clamp(1, 1024) as usize,
                                ) {
                                    Ok(out) => Arc::new(out),
                                    Err(e) => {
                                        self.note(format!("DeepTransform: {e}"));
                                        self.blank(fmt)
                                    }
                                }
                            }
                            DeepBlur => {
                                match deep_ops::deep_blur(
                                    &img,
                                    self.pf(n, "radius"),
                                    n.i("passes").max(1) as usize,
                                    n.f("z_tolerance"),
                                    n.i("max_samples").clamp(1, 1024) as usize,
                                ) {
                                    Ok(out) => Arc::new(out),
                                    Err(e) => {
                                        self.note(format!("DeepBlur: {e}"));
                                        self.blank(fmt)
                                    }
                                }
                            }
                            Add => Arc::new(ops::add_color(&img, n.c("color"))),
                            Brightness => {
                                Arc::new(ops::brightness(&img, n.f("gain"), n.f("offset")))
                            }
                            ContrastLum => {
                                Arc::new(ops::contrast_lum(&img, n.f("contrast"), n.f("pivot")))
                            }
                            ContrastRGB => Arc::new(ops::contrast_rgb(&img, n.f("contrast"))),
                            Gamma => Arc::new(ops::gamma(&img, n.f("gamma"))),
                            Invert => Arc::new(ops::invert(&img, n.f("amount"))),
                            Fade => Arc::new(ops::fade(&img, n.f("amount"), n.c("color"))),
                            Expand => Arc::new(ops::expand(&img, n.f("amount"))),
                            Compress => Arc::new(ops::compress(&img, n.f("amount"))),
                            Clamp => Arc::new(ops::clamp_signal(&img, n.f("low"), n.f("high"))),
                            AdjustHSV => {
                                Arc::new(ops::adjust_hsv(&img, n.f("hue"), n.f("sat"), n.f("val")))
                            }
                            HueCurves => Arc::new(ops::hue_curves(
                                &img,
                                n.f("hue"),
                                n.f("sat"),
                                n.f("gain"),
                                n.f("mix"),
                            )),
                            ColorCorrect => Arc::new(ops::color_correct(
                                &img,
                                n.f("lift"),
                                n.f("gamma"),
                                n.f("gain"),
                                n.f("saturation"),
                                1.0,
                            )),
                            ColorSpace => {
                                // Mode 4 is the OCIO branch: the two named
                                // spaces decide the transform, so no transfer
                                // function is hard-coded here.
                                if n.e("mode") == 4 {
                                    let src = n.t("source_space");
                                    let dst = n.t("dest_space");
                                    match self.ocio_processor(&src, &dst) {
                                        Ok(processor) => {
                                            Arc::new(ops::ocio_convert(&img, &processor))
                                        }
                                        Err(error) => {
                                            // Through note() so the log stays
                                            // bounded: an invalid OCIO pair is
                                            // re-reported on every proxy rebuild
                                            // and a raw push grew the vec forever.
                                            self.note(format!(
                                                "ColorSpace {}: {src} -> {dst}: {error}",
                                                n.name
                                            ));
                                            img.clone()
                                        }
                                    }
                                } else {
                                    Arc::new(ops::color_space(&img, n.e("mode")))
                                }
                            }
                            ColorLookup => Arc::new(color_lookup::render(
                                &img,
                                &[
                                    n.t("curve_master"),
                                    n.t("curve_red"),
                                    n.t("curve_green"),
                                    n.t("curve_blue"),
                                    n.t("curve_alpha"),
                                ],
                                [
                                    n.b("channel_master"),
                                    n.b("channel_r"),
                                    n.b("channel_g"),
                                    n.b("channel_b"),
                                    n.b("channel_a"),
                                ],
                                n.f("range_min"),
                                n.f("range_max"),
                                n.e("master_mode"),
                                n.e("luma_math"),
                                n.b("clamp_black"),
                                n.b("clamp_white"),
                                n.b("unpremult"),
                                n.f("mix"),
                            )),
                            Grade => Arc::new(ops::grade(
                                &img,
                                n.c("black_point"),
                                n.c("white_point"),
                                n.c("lift"),
                                n.c("gain"),
                                n.c("multiply"),
                                n.c("offset"),
                                n.c("gamma"),
                                n.b("reverse"),
                                n.b("clamp_black"),
                                n.b("clamp_white"),
                                n.f("mix"),
                            )),
                            FilmLook => {
                                let params = film_look::FilmLookParams {
                                    grain_amount: n.f("grain_amount"),
                                    grain_size: n.f("grain_size"),
                                    grain_color: n.c("grain_color"),
                                    grain_seed: n.i("grain_seed"),
                                    grain_tone_response: n.f("grain_tone_response"),
                                    halation_amount: n.f("halation_amount"),
                                    halation_size: n.f("halation_size"),
                                    halation_threshold: n.f("halation_threshold"),
                                    halation_color: n.c("halation_color"),
                                    bleach: n.f("bleach"),
                                    gate_amount: n.f("gate_amount"),
                                    gate_speed: n.f("gate_speed"),
                                    gate_seed: n.i("gate_seed"),
                                    vignette_amount: n.f("vignette_amount"),
                                    vignette_size: n.f("vignette_size"),
                                    vignette_softness: n.f("vignette_softness"),
                                    vignette_aspect: n.f("vignette_aspect"),
                                    dust_amount: n.f("dust_amount"),
                                    dust_size: n.f("dust_size"),
                                    dust_seed: n.i("dust_seed"),
                                    tint: n.c("tint"),
                                    tint_strength: n.f("tint_strength"),
                                    lut_enable: n.b("lut_enable"),
                                    lut_file: n.t("lut_file"),
                                    lut_mix: n.f("lut_mix"),
                                    mix: n.f("mix"),
                                    frame: frame as f32,
                                };
                                Arc::new(film_look::apply(&img, &params))
                            }
                            Premult => Arc::new(ops::premultiply_state(
                                &img,
                                n.e("channel"),
                                n.b("clamp"),
                            )),
                            Unpremult => Arc::new(ops::unpremultiply_state(
                                &img,
                                n.e("channel"),
                                n.b("clamp"),
                            )),
                            Crop => Arc::new(ops::crop(
                                &img,
                                self.pf(n, "left"),
                                self.pf(n, "top"),
                                self.pf(n, "right"),
                                self.pf(n, "bottom"),
                                self.pf(n, "softness"),
                                n.b("reformat"),
                                n.b("black_outside"),
                            )),
                            Reformat => {
                                // Width/Height always declare the output format;
                                // Type only decides how the source aspect is
                                // fitted into that format. Scale was removed.
                                let mode = n.e("mode");
                                let target_w = self.pi(n, "width").max(1) as usize;
                                let target_h = self.pi(n, "height").max(1) as usize;
                                Arc::new(ops::reformat(
                                    &img,
                                    mode,
                                    target_w,
                                    target_h,
                                    n.b("force"),
                                    n.b("center"),
                                    n.b("black_outside"),
                                ))
                            }
                            Erode => Arc::new(ops::erode(
                                &img,
                                self.pi(n, "size_x"),
                                self.pi(n, "size_y"),
                                n.e("mode") == 1,
                                n.i("iterations") as usize,
                                n.e("boundary") == 0,
                                n.b("unpremult"),
                                n.f("mix"),
                            )),
                            ColorSuppress => Arc::new(channel_tools::color_suppress(
                                &img,
                                n.f("red_suppress"),
                                n.f("green_suppress"),
                                n.f("blue_suppress"),
                                n.f("cyan_suppress"),
                                n.f("magenta_suppress"),
                                n.f("yellow_suppress"),
                                n.e("output_mode"),
                                n.b("preserve_luma"),
                                n.e("luma_math"),
                                n.b("unpremult"),
                                n.f("mix"),
                            )),
                            Saturation => Arc::new(ops::saturation(
                                &img,
                                n.f("saturation"),
                                n.e("luma_math"),
                                n.b("clamp_black"),
                                n.b("clamp_white"),
                                n.b("unpremult"),
                                n.f("mix"),
                            )),
                            DirectionalBlur => Arc::new(filter_ops::directional_blur(
                                &img,
                                n.v2("translate"),
                                n.f("rotate"),
                                n.v2("scale"),
                                n.b("uniform"),
                                n.f("skew_x"),
                                n.f("skew_y"),
                                n.e("skew_order"),
                                n.f("amount"),
                                n.v2("center"),
                                n.b("invert"),
                                n.e("filter"),
                                n.i("samples"),
                                n.b("centered"),
                                n.f("fading"),
                                n.b("clamp"),
                                n.b("black_outside"),
                                n.f("mix"),
                            )),
                            Godray => Arc::new(filter_ops::godray(
                                &img,
                                n.f("rotate"),
                                n.v2("scale"),
                                n.b("uniform"),
                                n.f("skew_x"),
                                n.f("skew_y"),
                                n.e("skew_order"),
                                n.f("amount"),
                                n.v2("center"),
                                n.b("invert"),
                                n.e("filter"),
                                n.b("clamp"),
                                n.b("black_outside"),
                                n.c("from_color"),
                                n.c("to_color"),
                                n.c("gamma"),
                                n.i("steps"),
                                n.b("max"),
                                n.f("mix"),
                            )),
                            Soften => Arc::new(filter_ops::soften(
                                &img,
                                n.f("amount"),
                                self.pv2(n, "size"),
                                n.b("uniform"),
                                n.e("filter"),
                                n.b("unpremult"),
                                n.f("mix"),
                            )),
                            Blur => Arc::new(ops::blur(
                                &img,
                                self.pf(n, "radius"),
                                n.i("passes").max(1) as usize,
                            )),
                            Sharpen => Arc::new(ops::sharpen(
                                &img,
                                n.f("amount"),
                                self.pf(n, "radius"),
                            )),
                            Normalize => Arc::new(ops::normalize_depth(
                                &img,
                                n.e("channel"),
                                n.f("range"),
                            )),
                            Glow => Arc::new(ops::glow(
                                &img,
                                n.f("threshold"),
                                self.pf(n, "radius"),
                                n.f("gain"),
                            )),
                            Defocus => {
                                let z = n
                                    .b("use_z")
                                    .then(|| self.slot(g, n, 1, frame, fmt))
                                    .flatten();
                                if img.deep.is_some() {
                                    match deep_ops::deep_defocus(
                                        &img,
                                        z.as_deref(),
                                        n.e("depth"),
                                        n.f("focus"),
                                        n.f("range"),
                                        self.pf(n, "radius"),
                                        n.f("near_blur"),
                                        n.f("far_blur"),
                                        n.b("invert_z"),
                                        n.f("mix"),
                                        n.i("max_samples").clamp(1, 1024) as usize,
                                    ) {
                                        Ok(out) => Arc::new(out),
                                        Err(e) => {
                                            self.note(format!("Defocus: {e}"));
                                            self.blank(fmt)
                                        }
                                    }
                                } else if let Some(z) = z {
                                    Arc::new(ops::z_defocus(
                                        &img,
                                        &z,
                                        n.e("depth"),
                                        n.f("focus"),
                                        n.f("range"),
                                        self.pf(n, "radius"),
                                        n.f("near_blur"),
                                        n.f("far_blur"),
                                        n.b("invert_z"),
                                        4,
                                        n.f("mix"),
                                    ))
                                } else {
                                    let b = ops::blur(&img, self.pf(n, "radius"), 4);
                                    Arc::new(ops::mix(&img, &b, n.f("mix")))
                                }
                            }
                            LumaKey => Arc::new(ops::luma_key(
                                &img,
                                n.f("low"),
                                n.f("high"),
                                n.b("invert"),
                                n.b("premult"),
                            )),
                            ChromaKey => Arc::new(ops::chroma_key(
                                &img,
                                n.c("key"),
                                n.f("tolerance"),
                                n.f("softness"),
                                n.f("spill"),
                            )),
                            Transform => {
                                if n.b("mb_enabled") {
                                    Arc::new(self.transform2d_motion_blur(g, n, &img, frame, fmt))
                                } else {
                                    Arc::new(ops::transform2d(
                                        &img,
                                        // Translation is authored in project pixels.
                                        // A proxy render has fewer pixels, so the
                                        // same authored offset must be scaled down or
                                        // the image jumps when the full render lands.
                                        self.pf(n, "x"),
                                        self.pf(n, "y"),
                                        n.param("scale_x").map(|p| p.value.as_f32()).unwrap_or(1.0),
                                        n.param("scale_y").map(|p| p.value.as_f32()).unwrap_or(1.0),
                                        n.f("angle"),
                                        n.f("center_x"),
                                        n.f("center_y"),
                                        n.b("wrap"),
                                    ))
                                }
                            }
                            Move2D => Arc::new(ops::transform2d(
                                &img,
                                self.pf(n, "x"),
                                self.pf(n, "y"),
                                n.param("scale_x").map(|p| p.value.as_f32()).unwrap_or(1.0),
                                n.param("scale_y").map(|p| p.value.as_f32()).unwrap_or(1.0),
                                n.f("angle"),
                                n.f("center_x"),
                                n.f("center_y"),
                                n.b("wrap"),
                            )),
                            Rotate => Arc::new(ops::rotate(
                                &img,
                                n.f("angle"),
                                n.f("center_x"),
                                n.f("center_y"),
                            )),
                            Scale => Arc::new(ops::scale(
                                &img,
                                n.f("x"),
                                n.f("y"),
                                n.f("center_x"),
                                n.f("center_y"),
                            )),
                            CornerPin => Arc::new(ops::corner_pin(
                                &img,
                                n.v2("tl"),
                                n.v2("tr"),
                                n.v2("br"),
                                n.v2("bl"),
                            )),
                            Tracking2D => {
                                Arc::new(tracking2d_transform(&img, n, frame as f32))
                            }
                            PlanarTracker => {
                                Arc::new(planar_tracker_transform(&img, n, frame as f32))
                            }
                            _ => img,
                        }
                    }
                }
            }
        }
    }
}

fn load_image(path: &str, premultiply: bool, force_linear: bool) -> Result<Image, String> {
    load_image_scaled(path, premultiply, force_linear, None)
}

/// Decode a still for display-only overlays such as the 3D Camera backdrop.
/// The image is premultiplied like FileIn output, so callers can reuse
/// `Image::to_rgba8_display` and get the same colour pipeline as a card plate.
pub fn load_still(path: &str) -> Result<Image, String> {
    load_image(path, true, false)
}

/// Choose an interaction decode size from header-only native dimensions.
/// Returns `None` when the source already fits the cap, so normal footage is
/// untouched.
fn proxy_dimensions(native: (u32, u32), limit: usize) -> Option<(u32, u32)> {
    let (w, h) = native;
    let longest = w.max(h) as usize;
    if longest <= limit {
        return None;
    }
    let scale = limit as f32 / longest as f32;
    Some((
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    ))
}

/// Decode a still, optionally shrinking it before the float conversion.
/// Resizing the 8-bit image first keeps a 42 MB 8K PNG from becoming a 600 MB
/// f32 buffer during interaction previews.
fn load_image_scaled(
    path: &str,
    premultiply: bool,
    force_linear: bool,
    target: Option<(u32, u32)>,
) -> Result<Image, String> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".exr") {
        // Layer selection belongs to Channels Manager, not to FileIn. The returned
        // Image keeps all EXR channels in its sidecar map.
        return exr_io::load(path, None, premultiply);
    }
    if lower.ends_with(".dpx") {
        return dpx_io::load(path, premultiply, force_linear, target);
    }

    let mut img = image::open(path).map_err(|e| e.to_string())?;
    // Float TIFF/PNG inputs are already linear; applying an sRGB transfer
    // again would crush highlight detail.
    let float_input = matches!(
        img.color(),
        image::ColorType::Rgb32F | image::ColorType::Rgba32F
    );
    if let Some((w, h)) = target {
        if w > 0 && h > 0 && (w < img.width() || h < img.height()) {
            img = img.thumbnail(w, h);
        }
    }
    let rgba = img.to_rgba32f();
    let (w, h) = rgba.dimensions();
    let raw = rgba.into_raw();
    let linear = force_linear || float_input || lower.ends_with(".hdr");
    let mut out = Image::new(w as usize, h as usize);
    out.alpha_state = if premultiply {
        AlphaState::Premultiplied
    } else {
        AlphaState::Straight
    };
    let mut max_a = 0.0f32;
    for i in 0..(w * h) as usize {
        let a = raw[i * 4 + 3];
        max_a = max_a.max(a);
        let (r, g, b) = (raw[i * 4], raw[i * 4 + 1], raw[i * 4 + 2]);
        let (r, g, b) = if linear {
            (r, g, b)
        } else {
            (srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b))
        };
        let k = if premultiply { a } else { 1.0 };
        out.px[i] = [r * k, g * k, b * k, a];
    }
    // Many EXR files have no alpha channel; treat them as opaque.
    if max_a < 1e-4 {
        for p in &mut out.px {
            let (r, g, b) = (p[0], p[1], p[2]);
            *p = [r, g, b, 1.0];
        }
        out.alpha_state = AlphaState::Opaque;
    }
    Ok(out)
}

/// Expand `####` or `%04d` style frame placeholders.
/// Normalise a user-typed path.
///
/// Path parameters are free text. Pasting a Windows "Copy as path" result puts
/// the whole thing inside double quotes, and copying from a shell often brings
/// trailing whitespace along; both make `std::fs` fail with a bare OS error
/// ("The filename, directory name, or volume label syntax is incorrect") that
/// says nothing about the real cause. Every path read goes through this.
pub fn clean_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return trimmed[1..trimmed.len() - 1].trim().to_string();
        }
    }
    trimmed.to_string()
}

pub fn expand_path(path: &str, frame: i32) -> String {
    let path = clean_path(path);
    let path = path.as_str();
    let mut out = String::new();
    let bytes: Vec<char> = path.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == '#' {
            let mut n = 0;
            while i + n < bytes.len() && bytes[i + n] == '#' {
                n += 1;
            }
            out.push_str(&format!("{:0width$}", frame, width = n));
            i += n;
        } else if bytes[i] == '%' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
            let mut j = i + 1;
            let mut digits = String::new();
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                digits.push(bytes[j]);
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == 'd' || bytes[j] == 'i') {
                let width = digits.parse::<usize>().unwrap_or(0);
                out.push_str(&format!("{:0width$}", frame, width = width));
                i = j + 1;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// Resolve a FileIn path for a timeline frame. Confirmed image sequences map
/// the timeline start to their first file and advance by `seq_step`; ordinary
/// paths keep the previous `#` / `%04d` behaviour.
pub fn file_in_path(n: &Node, frame: i32) -> String {
    let raw = n.t("path");
    if video::is_video(&raw) || raw.trim().is_empty() {
        return raw;
    }
    if !n.b("sequence") {
        return expand_path(&raw, frame);
    }
    let first = n.i("seq_first");
    let last = n.i("seq_last").max(first);
    let step = n.i("seq_step").max(1);
    let start = n.i("seq_start");
    let number = (first + frame.saturating_sub(start).saturating_mul(step)).clamp(first, last);
    expand_path(&raw, number)
}

/// Resolve the VDB file a compiled volume reads at `frame`.
pub fn volume_path(volume: &scene::CompiledVolume, frame: i32) -> String {
    scene::vdb_frame_path(
        &volume.path,
        volume.sequence,
        volume.seq_first,
        volume.seq_last,
        volume.seq_step,
        volume.seq_start,
        frame,
    )
}

/// Build the shared shading state for one compiled volume. Both the CPU
/// raymarch and the NanoVDB/wgpu pass read the same values, so a comp renders
/// the same look whichever backend is selected.
pub fn volume_shading(volume: &scene::CompiledVolume) -> scene::VolumeShading {
    scene::VolumeShading {
        density_scale: volume.density_scale,
        density_mode: volume.density_mode,
        quality: volume.quality,
        optical_distance_scale: if volume.placement == 2 { volume.scale.recip() } else { 1.0 },
        density_threshold: volume.density_threshold,
        density_gamma: volume.density_gamma,
        steps: volume.steps,
        smoke: volume.smoke,
        fire: volume.fire,
        emission_mode: scene::EmissionMode::from_index(volume.emission_mode),
        emission_gain: volume.emission_gain,
        fire_intensity: volume.fire_intensity,
        temperature_grid: volume.temperature_grid.clone(),
        temperature_scale: volume.temperature_scale,
        rgb_grids: volume.rgb_grids.clone(),
        solo: scene::volume::VolumeSolo::from_index(volume.solo),
        lighting: volume.lighting,
        self_shadow: volume.self_shadow,
        anisotropy: volume.anisotropy,
        multi_scatter: volume.multi_scatter,
        vector_grid: volume.vector_grid.clone(),
        velocity_streaks: volume.velocity_streaks,
    }
}

/// Find the nearest upstream FileIn path feeding `id`, starting from `slot`
/// on the first hop. Used by Channels Manager's EXR layer picker.
pub fn upstream_file_path(g: &Graph, id: NodeId, frame: i32, slot: usize) -> Option<String> {
    let mut current = Some(id);
    let mut seen = HashSet::new();
    let mut first = true;
    while let Some(id) = current {
        if !seen.insert(id) {
            return None;
        }
        let node = g.node(id)?;
        if node.kind == NodeKind::FileIn {
            let path = file_in_path(node, frame);
            if !path.trim().is_empty() {
                return Some(path);
            }
        }
        let input = if first { slot } else { 0 };
        first = false;
        current = node.inputs.get(input).copied().flatten();
    }
    None
}

/// Find the EXR a Cryptomatte node should read: its own override first, then
/// the nearest upstream FileIn along input slot 0. Null/FileOut pass-through
/// nodes are followed automatically.
pub fn cryptomatte_path(g: &Graph, id: NodeId, frame: i32) -> Option<String> {
    let mut current = Some(id);
    let mut seen = HashSet::new();
    while let Some(id) = current {
        if !seen.insert(id) {
            return None;
        }
        let node = g.node(id)?;
        let raw = node.t("path");
        if !raw.trim().is_empty() {
            return Some(file_in_path(node, frame));
        }
        current = node.inputs.first().copied().flatten();
    }
    None
}

pub fn write_png(img: &Image, path: &str, exposure: f32, gamma: f32) -> Result<(), String> {
    write_png_display(img, path, exposure, &DisplayEncode::Gamma(gamma))
}

/// Write a PNG through an explicit display encoder, so a colour-managed comp
/// produces the same picture on disk that the viewer shows.
pub fn write_png_display(
    img: &Image,
    path: &str,
    exposure: f32,
    display: &DisplayEncode,
) -> Result<(), String> {
    let data = img.to_rgba8_display(exposure, 0, display);
    let w = img.w as u32;
    let h = img.h as u32;
    let buf: image::RgbaImage =
        image::ImageBuffer::from_raw(w, h, data).ok_or_else(|| "buffer size".to_string())?;
    if let Some(parent) = PathBuf::from(path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    buf.save(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        multimerge_fg_mask_slot, multimerge_fg_slot, multimerge_mask_channel_key,
        multimerge_mask_invert_key, ExpressionLanguage, NodeKind, Value, MULTIMERGE_BG_SLOT,
        SCENE_CAM_SLOT, SCENE_OBJECT_START,
    };

    fn tiny_format() -> Format {
        Format {
            width: 4,
            height: 4,
            ..Format::default()
        }
    }

    #[test]
    fn display_modes_separate_opaque_rgb_from_rgba() {
        let img = Image::filled(1, 1, [0.5, 0.25, 0.0, 0.5]);
        let encode = DisplayEncode::Gamma(1.0);

        let rgba = img.to_rgba8_display(0.0, DISPLAY_CHANNEL_RGBA, &encode);
        let rgb = img.to_rgba8_display(0.0, DISPLAY_CHANNEL_RGB, &encode);

        assert_eq!(&rgba[..3], &rgb[..3]);
        assert_eq!(rgba[3], 128);
        assert_eq!(rgb[3], 255);
    }

    #[test]
    fn channel_views_unpremultiply_rgb_before_greyscale() {
        let mut img = Image::new(3, 1);
        img.px[0] = [0.5, 0.0, 0.0, 0.5];
        img.px[1] = [0.0, 0.5, 0.0, 0.5];
        img.px[2] = [0.0, 0.0, 0.5, 0.5];
        let encode = DisplayEncode::Gamma(1.0);

        for (channel, component) in [
            (DISPLAY_CHANNEL_R, 0),
            (DISPLAY_CHANNEL_G, 1),
            (DISPLAY_CHANNEL_B, 2),
        ] {
            let out = img.to_rgba8_display(0.0, channel, &encode);
            for pixel in 0..3 {
                let expected = if pixel == component { 255 } else { 0 };
                assert_eq!(out[pixel * 4], expected);
                assert_eq!(out[pixel * 4 + 1], expected);
                assert_eq!(out[pixel * 4 + 2], expected);
                assert_eq!(out[pixel * 4 + 3], 255);
            }
        }

        let alpha = img.to_rgba8_display(0.0, DISPLAY_CHANNEL_A, &encode);
        for pixel in 0..3 {
            assert_eq!(alpha[pixel * 4], 128);
            assert_eq!(alpha[pixel * 4 + 3], 255);
        }
    }

    #[test]
    fn straight_alpha_zero_keeps_rgb_visible() {
        let encode = DisplayEncode::Gamma(1.0);
        let straight = Image::filled(1, 1, [1.0, 0.0, 0.0, 0.0])
            .with_alpha_state(AlphaState::Straight);
        let premultiplied = Image::filled(1, 1, [1.0, 0.0, 0.0, 0.0])
            .with_alpha_state(AlphaState::Premultiplied);

        let out = straight.to_rgba8_display(0.0, DISPLAY_CHANNEL_RGBA, &encode);
        assert_eq!(out, [255, 0, 0, 0]);

        let out = premultiplied.to_rgba8_display(0.0, DISPLAY_CHANNEL_RGBA, &encode);
        assert_eq!(out, [0, 0, 0, 0]);
    }

    #[test]
    fn opaque_state_displays_stored_rgb_and_opaque_alpha() {
        let img = Image::filled(1, 1, [0.5, 0.0, 0.0, 0.0])
            .with_alpha_state(AlphaState::Opaque);
        let out = img.to_rgba8_display(0.0, DISPLAY_CHANNEL_RGBA, &DisplayEncode::Gamma(1.0));
        assert!(out[0] > 0);
        assert_eq!(out[3], 255);
    }

    #[test]
    fn premultiply_and_unpremultiply_conversions_round_trip() {
        let straight = Image::filled(1, 1, [0.5, 0.25, 0.0, 0.5])
            .with_alpha_state(AlphaState::Straight);
        let premultiplied = straight.as_premultiplied();
        assert_eq!(premultiplied.alpha_state, AlphaState::Premultiplied);
        assert!((premultiplied.px[0][0] - 0.25).abs() < 1e-6);
        assert!((premultiplied.px[0][1] - 0.125).abs() < 1e-6);

        let back = premultiplied.as_straight();
        assert_eq!(back.alpha_state, AlphaState::Straight);
        assert!((back.px[0][0] - 0.5).abs() < 1e-6);
        assert!((back.px[0][1] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn channels_manager_alpha_feeds_grid_warp_mesh_coverage() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::ColorWheel, [0.0, 0.0]);
        let channels = g.add_node(NodeKind::ChannelsManager, [100.0, 0.0]);
        let warp = g.add_node(NodeKind::GridWarp, [200.0, 0.0]);
        g.connect(source, channels, 0).unwrap();
        g.connect(channels, warp, 0).unwrap();
        {
            let node = g.node_mut(channels).unwrap();
            node.set_text("channel_r", "A.Color.R");
            node.set_text("channel_g", "A.Color.G");
            node.set_text("channel_b", "A.Color.B");
            node.set_text("channel_a", "One");
        }
        {
            let node = g.node_mut(warp).unwrap();
            node.param_mut("columns").unwrap().value = Value::Int(3);
            node.param_mut("rows").unwrap().value = Value::Int(3);
            let mut points = crate::model::node::grid_warp_points(3, 3);
            for (point, pos) in points.iter_mut().zip([
                [0.25, 0.25],
                [0.5, 0.2],
                [0.75, 0.25],
                [0.2, 0.5],
                [0.5, 0.5],
                [0.8, 0.5],
                [0.25, 0.75],
                [0.5, 0.8],
                [0.75, 0.75],
            ]) {
                point.pos = pos;
            }
            node.set_points("points", points);
        }
        let out = Renderer::new().render(&g, warp, 1, &fmt).unwrap();
        assert!(out.pixel_at(0, 0)[3] < 0.05, "outside mesh must be transparent");
        assert!(out.pixel_at(2, 2)[3] > 0.95, "inside mesh must stay opaque");

        // This is the exact configuration in GrdiWarpProb.noda: Alpha = Zero
        // erases coverage before GridWarp ever sees the plate.
        g.node_mut(channels).unwrap().set_text("channel_a", "Zero");
        let out = Renderer::new().render(&g, warp, 1, &fmt).unwrap();
        assert!(out.pixel_at(2, 2)[3] < 0.05, "zero alpha must stay transparent");
    }

    #[test]
    fn channels_manager_can_render_straight_rgba_with_empty_alpha() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let channels = g.add_node(NodeKind::ChannelsManager, [100.0, 0.0]);
        g.connect(source, channels, 0).unwrap();
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 0.0, 0.0, 1.0]);
        {
            let node = g.node_mut(channels).unwrap();
            node.set_text("channel_r", "A.Color.R");
            node.set_text("channel_g", "A.Color.G");
            node.set_text("channel_b", "A.Color.B");
            node.set_text("channel_a", "Zero");
            node.param_mut("alpha_state").unwrap().value = Value::Int(1);
        }

        let out = Renderer::new().render(&g, channels, 1, &fmt).unwrap();
        assert_eq!(out.alpha_state, AlphaState::Straight);
        assert_eq!(out.pixel_at(2, 2)[3], 0.0);
        assert!(out.pixel_at(2, 2)[0] > 0.0);

        let display = out.to_rgba8_display(0.0, DISPLAY_CHANNEL_RGBA, &DisplayEncode::Gamma(1.0));
        assert!(display[0] > 0, "straight RGB must remain visible at alpha 0");
        assert_eq!(display[3], 0);
    }

    #[test]
    fn straight_state_survives_downstream_effects() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let channels = g.add_node(NodeKind::ChannelsManager, [100.0, 0.0]);
        let blur = g.add_node(NodeKind::Blur, [200.0, 0.0]);
        g.connect(source, channels, 0).unwrap();
        g.connect(channels, blur, 0).unwrap();
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 0.0, 0.0, 1.0]);
        {
            let node = g.node_mut(channels).unwrap();
            node.set_text("channel_r", "A.Color.R");
            node.set_text("channel_g", "A.Color.G");
            node.set_text("channel_b", "A.Color.B");
            node.set_text("channel_a", "Zero");
            node.param_mut("alpha_state").unwrap().value = Value::Int(1);
        }
        g.node_mut(blur).unwrap().param_mut("radius").unwrap().value = Value::Float(1.0);

        let out = Renderer::new().render(&g, blur, 1, &fmt).unwrap();
        assert_eq!(out.alpha_state, AlphaState::Straight);
        let display = out.to_rgba8_display(0.0, DISPLAY_CHANNEL_RGBA, &DisplayEncode::Gamma(1.0));
        assert!(display[0] > 0, "blur must not reinterpret straight RGB as premultiplied");
        assert_eq!(display[3], 0);
    }

    fn roto_with_track(track_node: &str, auto: bool) -> Node {
        let mut node = Node::new(99, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        node.set_text("track_node", track_node);
        if let Some(p) = node.param_mut("track_auto") {
            p.value = Value::Bool(auto);
        }
        node
    }

    #[test]
    fn roto_track_paint_picks_an_explicit_tracker_or_the_first_one() {
        let mut g = Graph::new();
        let first = g.add_node_named(NodeKind::Tracking2D, "Tracker1".into(), [0.0, 0.0]);
        let second = g.add_node_named(NodeKind::PlanarTracker, "Tracker2".into(), [0.0, 0.0]);

        let explicit = roto_with_track("Tracker2", false);
        assert_eq!(roto_tracker_node(&g, &explicit).map(|t| t.id), Some(second));

        let auto = roto_with_track("", true);
        assert_eq!(roto_tracker_node(&g, &auto).map(|t| t.id), Some(first));

        let manual = roto_with_track("", false);
        assert!(roto_tracker_node(&g, &manual).is_none());
    }

    fn assert_pixel_near(actual: [f32; 4], expected: [f32; 4]) {
        for channel in 0..4 {
            assert!(
                (actual[channel] - expected[channel]).abs() < 1.0e-5,
                "channel {channel}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    #[test]
    fn clean_path_strips_the_quotes_windows_copy_as_path_adds() {
        assert_eq!(
            clean_path("\"C:\\Users\\me\\sky.hdr\""),
            "C:\\Users\\me\\sky.hdr"
        );
        assert_eq!(clean_path("  /maps/sky.exr \n"), "/maps/sky.exr");
        assert_eq!(clean_path("'./plate.####.exr'"), "./plate.####.exr");
        // A lone quote is part of the name, not a wrapper to strip.
        assert_eq!(clean_path("\"half"), "\"half");
        assert_eq!(clean_path(""), "");
        // Expansion still sees the cleaned text, so a quoted sequence works.
        assert_eq!(expand_path("\"shot_##.exr\"", 7), "shot_07.exr");
    }

    #[test]
    fn invalidating_one_node_drops_its_downstream_only() {
        let mut graph = Graph::new();
        let a = graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let b = graph.add_node(NodeKind::Blur, [0.0, 0.0]);
        let c = graph.add_node(NodeKind::Blur, [0.0, 0.0]);
        let unrelated = graph.add_node(NodeKind::Background, [0.0, 0.0]);
        graph.node_mut(b).unwrap().inputs[0] = Some(a);
        graph.node_mut(c).unwrap().inputs[0] = Some(b);

        let mut renderer = Renderer::new();
        for id in [a, b, c, unrelated] {
            let image = Arc::new(Image::filled(4, 4, [1.0; 4]));
            renderer.cache_bytes += image_bytes(&image);
            renderer.cache.insert((id, 0, 4, 4), image);
            renderer.cache_order.push_back((id, 0, 4, 4));
        }
        renderer.invalidate_from(&graph, b);
        assert!(!renderer.cache.contains_key(&(b, 0, 4, 4)));
        assert!(!renderer.cache.contains_key(&(c, 0, 4, 4)));
        // An upstream source and a separate branch keep their decoded pixels.
        assert!(renderer.cache.contains_key(&(a, 0, 4, 4)));
        assert!(renderer.cache.contains_key(&(unrelated, 0, 4, 4)));
        assert_eq!(
            renderer.cache_bytes,
            2 * image_bytes(&Arc::new(Image::filled(4, 4, [1.0; 4])))
        );
    }

    #[test]
    fn cache_accounting_includes_sidecar_channels() {
        let mut img = Image::new(4, 4);
        let pixels_only = image_bytes(&img);
        assert_eq!(pixels_only, 16 * 16);
        // A multi-layer EXR keeps every AOV beside the colour pixels. Leaving
        // them out of the budget let the file cache grow past its limit.
        img.channels.insert("Depth.Z".into(), vec![0.0; 16]);
        img.channels.insert("Normal.X".into(), vec![0.0; 16]);
        assert_eq!(image_bytes(&img), pixels_only + 2 * 16 * 4);
    }

    #[test]
    fn default_text_node_renders_without_panicking() {
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Text, [0.0, 0.0]);
        let fmt = Format {
            width: 320,
            height: 180,
            ..Format::default()
        };
        let mut r = Renderer::new();
        let img = r.render(&g, id, 1, &fmt).expect("default Text must render");
        assert_eq!((img.w, img.h), (320, 180));
        assert!(img.px.iter().any(|p| p[3] > 0.0), "default text is visible");
    }

    /// Build the standard 3D test rig: a camera at +Z looking at the origin,
    /// a card at the origin, and a ScanlineRender tying them together.
    fn scanline_rig(
        g: &mut Graph,
        card: crate::model::NodeId,
        camera: crate::model::NodeId,
    ) -> crate::model::NodeId {
        let hub = g.add_node(NodeKind::Scene3D, [200.0, 0.0]);
        g.connect(camera, hub, SCENE_CAM_SLOT).unwrap();
        g.connect(card, hub, SCENE_OBJECT_START).unwrap();
        let render = g.add_node(NodeKind::ScanlineRender, [400.0, 0.0]);
        g.connect(hub, render, 0).unwrap();
        render
    }

    fn colour_background(g: &mut Graph, c: [f32; 4]) -> crate::model::NodeId {
        let bg = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(bg).unwrap().param_mut("color").unwrap().value = crate::model::Value::Color(c);
        bg
    }

    #[test]
    fn multimerge_composites_foregrounds_in_slot_order_with_own_opacity() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let bg = colour_background(&mut g, [0.0, 0.0, 1.0, 1.0]);
        let red = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        let green = colour_background(&mut g, [0.0, 1.0, 0.0, 1.0]);
        let merge = g.add_node(NodeKind::MultiMerge, [200.0, 0.0]);
        g.connect(bg, merge, MULTIMERGE_BG_SLOT).unwrap();
        g.connect(red, merge, multimerge_fg_slot(0)).unwrap();
        g.connect(green, merge, multimerge_fg_slot(1)).unwrap();

        // FG0 disabled: the second foreground lands directly on BG.
        g.node_mut(merge).unwrap().set_f("fg0_opacity", 0.0);
        let img = Renderer::new().render(&g, merge, 1, &fmt).unwrap();
        assert_pixel_near(img.pixel_at(1, 1), [0.0, 1.0, 0.0, 1.0]);

        // FG1 disabled: the first foreground wins instead.
        let n = g.node_mut(merge).unwrap();
        n.set_f("fg0_opacity", 1.0);
        n.set_f("fg1_opacity", 0.0);
        let img = Renderer::new().render(&g, merge, 1, &fmt).unwrap();
        assert_pixel_near(img.pixel_at(1, 1), [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn multimerge_applies_each_foreground_mask_only_to_its_foreground() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let bg = colour_background(&mut g, [0.0, 0.0, 1.0, 1.0]);
        let red = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        let green = colour_background(&mut g, [0.0, 1.0, 0.0, 1.0]);
        let mask0 = colour_background(&mut g, [1.0, 1.0, 1.0, 0.25]);
        let mask1 = colour_background(&mut g, [1.0, 1.0, 1.0, 0.5]);
        let merge = g.add_node(NodeKind::MultiMerge, [200.0, 0.0]);
        g.connect(bg, merge, MULTIMERGE_BG_SLOT).unwrap();
        g.connect(red, merge, multimerge_fg_slot(0)).unwrap();
        g.connect(green, merge, multimerge_fg_slot(1)).unwrap();
        g.connect(mask0, merge, multimerge_fg_mask_slot(0))
            .unwrap();
        g.connect(mask1, merge, multimerge_fg_mask_slot(1))
            .unwrap();

        // red @ 0.25 over blue, then green @ 0.5 over that result.
        let img = Renderer::new().render(&g, merge, 1, &fmt).unwrap();
        assert_pixel_near(img.pixel_at(1, 1), [0.125, 0.5, 0.375, 1.0]);

        // Removing Mask0 kills only FG0. FG1 remains visible at full strength.
        g.node_mut(mask0).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 1.0, 1.0, 0.0]);
        let img = Renderer::new().render(&g, merge, 1, &fmt).unwrap();
        assert_pixel_near(img.pixel_at(1, 1), [0.0, 0.5, 0.5, 1.0]);

        // Conversely, removing Mask1 leaves only the masked red foreground.
        g.node_mut(mask0).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 1.0, 1.0, 1.0]);
        g.node_mut(mask1).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 1.0, 1.0, 0.0]);
        let img = Renderer::new().render(&g, merge, 1, &fmt).unwrap();
        assert_pixel_near(img.pixel_at(1, 1), [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn multimerge_foreground_mask_channel_and_invert_are_independent() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let bg = colour_background(&mut g, [0.0, 0.0, 1.0, 1.0]);
        let red = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        // Low alpha but full red: Alpha and Red produce very different mattes.
        let mask = colour_background(&mut g, [1.0, 0.0, 0.0, 0.25]);
        let merge = g.add_node(NodeKind::MultiMerge, [200.0, 0.0]);
        g.connect(bg, merge, MULTIMERGE_BG_SLOT).unwrap();
        g.connect(red, merge, multimerge_fg_slot(0)).unwrap();
        g.connect(mask, merge, multimerge_fg_mask_slot(0))
            .unwrap();

        let img = Renderer::new().render(&g, merge, 1, &fmt).unwrap();
        assert_pixel_near(img.pixel_at(1, 1), [0.25, 0.0, 0.75, 1.0]);

        g.node_mut(merge)
            .unwrap()
            .param_mut(&multimerge_mask_channel_key(0))
            .unwrap()
            .value = Value::Enum(1);
        let img = Renderer::new().render(&g, merge, 1, &fmt).unwrap();
        assert_pixel_near(img.pixel_at(1, 1), [1.0, 0.0, 0.0, 1.0]);

        g.node_mut(merge)
            .unwrap()
            .param_mut(&multimerge_mask_invert_key(0))
            .unwrap()
            .value = Value::Bool(true);
        let img = Renderer::new().render(&g, merge, 1, &fmt).unwrap();
        assert_pixel_near(img.pixel_at(1, 1), [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn multimerge_has_no_universal_mask_socket() {
        assert_eq!(NodeKind::MultiMerge.mask_slot(), usize::MAX);
        let node = Node::new(1, NodeKind::MultiMerge, "MultiMerge1".into(), [0.0, 0.0]);
        assert_eq!(
            node.input_labels(),
            vec!["Background", "FG0", "Mask0"]
        );
        // Strength still blends against BG, not against the first matte.
        assert_eq!(effect_baseline_slot(&node), MULTIMERGE_BG_SLOT);
    }

    #[test]
    fn camera_img_plate_stays_a_viewing_aid_when_rendered_directly() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let plate = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        let camera = g.add_node(NodeKind::Camera3D, [200.0, 0.0]);
        g.connect(plate, camera, 0).unwrap();
        let img = Renderer::new().render(&g, camera, 1, &fmt).unwrap();
        assert_eq!(img.pixel_at(1, 1)[3], 0.0, "a camera is not an image filter");
    }

    #[test]
    fn scanline_render_draws_a_textured_card() {
        let fmt = Format { width: 160, height: 90, ..Format::default() };
        let mut g = Graph::new();
        let plate = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        let card = g.add_node(NodeKind::Card3D, [200.0, 0.0]);
        {
            let n = g.node_mut(card).unwrap();
            n.set_f("width", 100.0);
            n.set_f("height", 100.0);
        }
        g.connect(plate, card, 0).unwrap();

        let camera = g.add_node(NodeKind::Camera3D, [200.0, 150.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 10.0);
        let render = scanline_rig(&mut g, card, camera);

        let img = Renderer::new().render(&g, render, 1, &fmt).unwrap();
        assert_eq!((img.w, img.h), (160, 90));
        let centre = img.pixel_at(80, 45);
        assert!((centre[0] - 1.0).abs() < 1e-3, "centre should be the plate: {centre:?}");
        assert!((centre[3] - 1.0).abs() < 1e-3, "centre should be opaque: {centre:?}");
    }

    #[test]
    fn raytrace_render_without_a_camera_returns_an_opaque_frame() {
        let fmt = Format { width: 32, height: 32, ..Format::default() };
        let mut g = Graph::new();
        let render = g.add_node(NodeKind::RaytraceRender, [0.0, 0.0]);
        let img = Renderer::new().render(&g, render, 1, &fmt).unwrap();
        assert_eq!((img.w, img.h), (32, 32));
        assert!(img.px.iter().all(|p| p[3] == 1.0));
    }

    #[test]
    fn scanline_render_uses_keyed_3d_transforms() {
        use crate::model::{Interp, Value};

        let fmt = Format { width: 160, height: 90, ..Format::default() };
        let mut g = Graph::new();
        let plate = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        let card = g.add_node(NodeKind::Card3D, [200.0, 0.0]);
        {
            let n = g.node_mut(card).unwrap();
            n.set_f("width", 100.0);
            n.set_f("height", 100.0);
            let p = n.param_mut("translate_x").unwrap();
            p.set_key(1.0, Value::Float(0.0), Interp::Constant);
            p.set_key(10.0, Value::Float(200.0), Interp::Constant);
        }
        g.connect(plate, card, 0).unwrap();

        let camera = g.add_node(NodeKind::Camera3D, [200.0, 150.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 10.0);
        let render = scanline_rig(&mut g, card, camera);

        let visible = Renderer::new().render(&g, render, 1, &fmt).unwrap();
        let moved_away = Renderer::new().render(&g, render, 10, &fmt).unwrap();
        let a = visible.pixel_at(80, 45);
        let b = moved_away.pixel_at(80, 45);
        assert!(a[0] > 0.9 && a[3] > 0.9, "frame 1 should show the card: {a:?}");
        assert!(
            b[0] < 0.01 && b[3] < 0.01,
            "frame 10 should show the keyed card moved off-centre: {b:?}"
        );
    }

    #[test]
    fn scanline_render_draws_a_text3d_object() {
        let fmt = Format { width: 160, height: 90, ..Format::default() };
        let mut g = Graph::new();
        let text = g.add_node(NodeKind::Text3D, [200.0, 0.0]);
        {
            let n = g.node_mut(text).unwrap();
            n.set_f("size", 10.0);
            n.set_f("extrude", 0.0);
        }
        let camera = g.add_node(NodeKind::Camera3D, [200.0, 150.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 10.0);
        let render = scanline_rig(&mut g, text, camera);

        let img = Renderer::new().render(&g, render, 1, &fmt).unwrap();
        assert_eq!((img.w, img.h), (160, 90));
        let opaque = img.px.iter().filter(|p| p[3] > 0.01).count();
        assert!(opaque > 0, "3D Text must rasterise visible glyphs");
    }

    #[test]
    fn scanline_render_draws_a_particle3d_emitter() {
        if !NodeKind::Particle3D.is_creatable() { return; } // gated in Master
        let fmt = Format { width: 160, height: 90, ..Format::default() };
        let mut g = Graph::new();
        let emitter = g.add_node(NodeKind::Particle3D, [200.0, 0.0]);
        {
            let n = g.node_mut(emitter).unwrap();
            n.set_f("birth_rate", 120.0);
            n.set_f("shape", 0.0);
            n.set_f("velocity_y", 0.0);
            n.set_f("gravity_y", 0.0);
            n.set_f("size_start", 0.8);
            n.set_f("size_end", 0.8);
            n.set_f("life_min", 4.0);
            n.set_f("life_max", 4.0);
        }
        let camera = g.add_node(NodeKind::Camera3D, [200.0, 150.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 5.0);
        let render = scanline_rig(&mut g, emitter, camera);

        let img = Renderer::new().render(&g, render, 24, &fmt).unwrap();
        assert_eq!((img.w, img.h), (160, 90));
        let opaque = img.px.iter().filter(|p| p[3] > 0.01).count();
        assert!(opaque > 0, "the 3D Particles node must rasterise visible sprites");
    }

    #[test]
    fn particle_motion_blur_stretches_the_sprite() {
        if !NodeKind::Particle3D.is_creatable() { return; }
        let fmt = Format { width: 128, height: 72, ..Format::default() };
        let mut g = Graph::new();
        let emitter = g.add_node(NodeKind::Particle3D, [200.0, 0.0]);
        {
            let n = g.node_mut(emitter).unwrap();
            n.set_f("birth_rate", 30.0);
            n.set_f("shape", 0.0);
            n.set_f("velocity_y", 2.5);
            n.set_f("velocity_variance", 0.0);
            n.set_f("gravity_y", 0.0);
            n.set_f("turbulence", 0.0);
            n.set_f("drag", 0.0);
            n.set_f("simulation_start", 8.0);
            n.set_f("life_min", 3.0);
            n.set_f("life_max", 3.0);
            n.set_f("size_start", 0.25);
            n.set_f("size_end", 0.25);
        }
        let camera = g.add_node(NodeKind::Camera3D, [200.0, 150.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 6.0);
        let render = scanline_rig(&mut g, emitter, camera);
        let count = |img: &crate::engine::Image| -> usize {
            img.px.iter().filter(|p| p[3] > 0.01).count()
        };
        let sharp = Renderer::new().render(&g, render, 0, &fmt).unwrap();
        let sharp_count = count(&sharp);
        g.node_mut(emitter).unwrap().set_f("motion_blur", 1.0);
        let blurred = Renderer::new().render(&g, render, 0, &fmt).unwrap();
        assert!(
            count(&blurred) > sharp_count,
            "stretched sprites should cover more pixels ({sharp_count} -> {})",
            count(&blurred)
        );
    }

    #[test]
    fn particle_simulation_start_preloads_a_later_state() {
        if !NodeKind::Particle3D.is_creatable() { return; }
        let fmt = Format { width: 128, height: 72, ..Format::default() };
        let mut g = Graph::new();
        let emitter = g.add_node(NodeKind::Particle3D, [200.0, 0.0]);
        g.node_mut(emitter).unwrap().set_f("birth_rate", 90.0);
        let camera = g.add_node(NodeKind::Camera3D, [200.0, 150.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 6.0);
        let render = scanline_rig(&mut g, emitter, camera);
        let count = |img: &crate::engine::Image| -> usize {
            img.px.iter().filter(|p| p[3] > 0.01).count()
        };
        let head = Renderer::new().render(&g, render, 0, &fmt).unwrap();
        let head_count = count(&head);
        g.node_mut(emitter).unwrap().set_f("simulation_start", 150.0);
        let preloaded = Renderer::new().render(&g, render, 0, &fmt).unwrap();
        let preloaded_count = count(&preloaded);
        assert!(
            preloaded_count > head_count * 3,
            "frame 0 with Initial State 150 should show an established spray ({head_count} -> {preloaded_count})"
        );
        // Visiting other frames first must not change the preloaded state.
        let mut renderer = Renderer::new();
        let expected = renderer.render(&g, render, 0, &fmt).unwrap();
        for frame in [12, 90, 3] {
            let _ = renderer.render(&g, render, frame, &fmt);
        }
        assert_eq!(expected.px, renderer.render(&g, render, 0, &fmt).unwrap().px);
    }

    #[test]
    fn particle_scrubbing_is_independent_of_frame_visit_order() {
        if !NodeKind::Particle3D.is_creatable() { return; }
        let fmt = Format { width: 96, height: 54, ..Format::default() };
        let mut g = Graph::new();
        let emitter = g.add_node(NodeKind::Particle3D, [200.0, 0.0]);
        g.node_mut(emitter).unwrap().set_f("birth_rate", 90.0);
        let camera = g.add_node(NodeKind::Camera3D, [200.0, 150.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 6.0);
        let render = scanline_rig(&mut g, emitter, camera);
        let mut renderer = Renderer::new();
        let expected = renderer.render(&g, render, 47, &fmt).unwrap();
        for frame in [0, 30, 12, 44, 3] {
            let _ = renderer.render(&g, render, frame, &fmt);
        }
        let actual = renderer.render(&g, render, 47, &fmt).unwrap();
        assert_eq!(expected.px, actual.px, "scrubbing must never change frame 47");
    }

    #[test]
    fn scanline_render_samples_an_imported_animation_per_frame() {
        // The model slides one metre to the right over one second. Rendering
        // two frames a second apart must move the lit silhouette with it, which
        // is the whole point of importing FBX curves.
        let dir = std::env::temp_dir().join(format!("noda-anim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("slide.fbx");
        std::fs::write(&path, crate::engine::scene::fbx_model::fixtures::animated_triangle())
            .unwrap();

        let fmt = Format { width: 160, height: 90, ..Format::default() };
        let mut g = Graph::new();
        let model = g.add_node(NodeKind::Model3D, [0.0, 0.0]);
        g.node_mut(model).unwrap().param_mut("model_path").unwrap().value =
            crate::model::Value::Text(path.to_string_lossy().into_owned());
        let camera = g.add_node(NodeKind::Camera3D, [200.0, 150.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 5.0);
        let render = scanline_rig(&mut g, model, camera);

        let centroid = |img: &crate::engine::Image| -> Option<f32> {
            let mut sum = 0.0;
            let mut count = 0.0;
            for y in 0..img.h {
                for x in 0..img.w {
                    if img.pixel_at(x, y)[3] > 0.01 {
                        sum += x as f32;
                        count += 1.0;
                    }
                }
            }
            (count > 0.0).then_some(sum / count)
        };

        let mut renderer = Renderer::new();
        let first = renderer.render(&g, render, 0, &fmt).unwrap();
        let second = renderer.render(&g, render, 24, &fmt).unwrap();
        let (Some(left), Some(right)) = (centroid(&first), centroid(&second)) else {
            panic!("the imported mesh must rasterise on both frames");
        };
        assert!(
            right > left + 15.0,
            "frame 24 should sit further right than frame 0: {left} -> {right}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scanline_render_without_a_camera_returns_the_background() {
        let fmt = Format { width: 32, height: 32, ..Format::default() };
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let render = g.add_node(NodeKind::ScanlineRender, [200.0, 0.0]);
        g.connect(card, render, 0).unwrap();
        g.node_mut(render).unwrap().param_mut("background").unwrap().value =
            crate::model::Value::Color([0.0, 0.0, 1.0, 1.0]);

        let mut r = Renderer::new();
        let img = r.render(&g, render, 1, &fmt).unwrap();
        assert_eq!(img.pixel_at(16, 16), [0.0, 0.0, 1.0, 1.0]);
        assert!(
            r.log.iter().any(|m| m.contains("no Camera3D")),
            "the missing camera must be reported: {:?}",
            r.log
        );
    }

    #[test]
    fn scanline_render_orders_cards_by_depth() {
        let fmt = Format { width: 64, height: 64, ..Format::default() };
        let mut g = Graph::new();
        let red = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        let blue = colour_background(&mut g, [0.0, 0.0, 1.0, 1.0]);

        let near = g.add_node(NodeKind::Card3D, [0.0, 100.0]);
        g.connect(red, near, 0).unwrap();
        g.node_mut(near).unwrap().set_f("translate_z", 4.0);
        g.node_mut(near).unwrap().set_f("width", 50.0);
        g.node_mut(near).unwrap().set_f("height", 50.0);

        let far = g.add_node(NodeKind::Card3D, [0.0, 200.0]);
        g.connect(blue, far, 0).unwrap();
        g.node_mut(far).unwrap().set_f("translate_z", -4.0);
        g.node_mut(far).unwrap().set_f("width", 50.0);
        g.node_mut(far).unwrap().set_f("height", 50.0);

        let merge = g.add_node(NodeKind::Merge, [200.0, 100.0]);
        g.connect(near, merge, 0).unwrap();
        g.connect(far, merge, 1).unwrap();

        let camera = g.add_node(NodeKind::Camera3D, [200.0, 250.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 10.0);
        let render = scanline_rig(&mut g, merge, camera);

        let img = Renderer::new().render(&g, render, 1, &fmt).unwrap();
        let centre = img.pixel_at(32, 32);
        assert!(centre[0] > 0.9 && centre[2] < 0.1, "near card must win: {centre:?}");
    }

    /// A card placed outside the frame must be brought into frame by a
    /// `Transform3D`, which proves the parent transform reaches the geometry.
    #[test]
    fn transform3d_reaches_the_rendered_geometry() {
        let fmt = Format { width: 64, height: 64, ..Format::default() };
        let mut g = Graph::new();
        let plate = colour_background(&mut g, [1.0, 1.0, 1.0, 1.0]);
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        {
            let n = g.node_mut(card).unwrap();
            n.set_f("width", 1.0);
            n.set_f("height", 1.0);
            n.set_f("translate_x", 5.0);
        }
        g.connect(plate, card, 0).unwrap();

        let camera = g.add_node(NodeKind::Camera3D, [200.0, 100.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 10.0);

        // Without the parent transform the card sits off the right edge.
        let render = scanline_rig(&mut g, card, camera);
        let img = Renderer::new().render(&g, render, 1, &fmt).unwrap();
        assert!(img.pixel_at(32, 32)[3] < 0.01, "card should be off frame");

        // Put an Axis above the card and pull it back to the centre. The
        // camera stays on the hub's CAM socket, so insert the rig inside the
        // hub rather than replacing the renderer's Scene connection.
        let hub = g.node(render).unwrap().inputs[0].unwrap();
        g.node_mut(hub).unwrap().inputs[1] = None;
        let axis = g.add_node(NodeKind::Transform3D, [0.0, 100.0]);
        g.node_mut(axis).unwrap().set_f("translate_x", -5.0);
        g.connect(card, axis, 0).unwrap();
        g.connect(axis, hub, 1).unwrap();

        let img = Renderer::new().render(&g, render, 1, &fmt).unwrap();
        let centre = img.pixel_at(32, 32);
        assert!(centre[3] > 0.9, "the parent transform should centre the card: {centre:?}");
    }

    /// A wider lens brings a card that a normal lens misses into frame.
    #[test]
    fn camera_focal_length_changes_what_is_in_frame() {
        let fmt = Format { width: 64, height: 64, ..Format::default() };
        let mut g = Graph::new();
        let plate = colour_background(&mut g, [1.0, 1.0, 1.0, 1.0]);
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        {
            let n = g.node_mut(card).unwrap();
            n.set_f("width", 1.0);
            n.set_f("height", 1.0);
            n.set_f("translate_x", 5.0);
        }
        g.connect(plate, card, 0).unwrap();
        let camera = g.add_node(NodeKind::Camera3D, [200.0, 100.0]);
        g.node_mut(camera).unwrap().set_f("translate_z", 10.0);
        let render = scanline_rig(&mut g, card, camera);

        let covered = |img: &Image| img.px.iter().filter(|p| p[3] > 0.5).count();

        let normal = Renderer::new().render(&g, render, 1, &fmt).unwrap();
        assert_eq!(covered(&normal), 0, "50 mm should miss a card 5 units off axis");

        g.node_mut(camera).unwrap().set_f("focal", 18.0);
        let wide = Renderer::new().render(&g, render, 1, &fmt).unwrap();
        assert!(covered(&wide) > 0, "18 mm should bring it into frame");
    }

    /// The committed 3D reference comp must survive a round trip through the
    /// project format and still render two cards through a perspective camera.
    #[test]
    fn three_d_reference_comp_loads_and_renders() {
        let path = std::path::Path::new("Comps/3D Cards.noda");
        if !path.exists() {
            // A packaged build may not ship the comps folder; nothing to check.
            return;
        }
        let project = crate::model::Project::load(path).expect("reference comp must load");
        let render = project
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ScanlineRender)
            .map(|n| n.id)
            .expect("reference comp must contain a ScanlineRender");

        let mut r = Renderer::new();
        let img = r.render(&project.graph, render, 0, &project.format).expect("must render");
        assert_eq!((img.w, img.h), (1280, 720));

        // The back card is dark blue, the front card is warm: both must be on
        // screen, and the frame must be transparent where neither card reaches.
        let blue = img.pixel_at(900, 200);
        assert!(blue[2] > blue[0] && blue[3] > 0.9, "back card missing: {blue:?}");
        let warm = img.pixel_at(300, 500);
        assert!(warm[0] > warm[2] && warm[3] > 0.9, "front card missing: {warm:?}");
        assert!(img.pixel_at(20, 20)[3] < 0.05, "top-left should be empty");
        assert!(r.log.iter().all(|m| !m.contains("no Camera3D")));
    }

    /// The VDB reference comp must load, resolve its numbered frame and decode
    /// the CC0 volume into the renderer's bounded cache. No volume shading is
    /// expected yet, so the image itself stays at the render's background.
    #[test]
    fn vdb_reference_comp_loads_and_decodes_volume() {
        if !NodeKind::VdbIn.is_creatable() { return; } // gated in Master
        let path = std::path::Path::new("Comps/VDB Reference.noda");
        if !path.exists() {
            return;
        }
        let project = crate::model::Project::load(path).expect("VDB comp must load");
        let render = project
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ScanlineRender)
            .map(|n| n.id)
            .expect("VDB comp must contain a ScanlineRender");
        let mut r = Renderer::new();
        let img = r
            .render(&project.graph, render, 0, &project.format)
            .expect("must render");
        assert_eq!((img.w, img.h), (1280, 720));
        let visible = img
            .px
            .iter()
            .filter(|p| (p[0] - 0.02).abs() > 0.01 || (p[1] - 0.03).abs() > 0.01)
            .count();
        assert!(visible > 100, "the volume must change pixels: {visible}");
        assert_eq!(r.volumes.len(), 1, "the CC0 frame must be cached");
        assert!(
            r.log.iter().all(|m| !m.contains("cannot read") && !m.contains("no VDB file set")),
            "unexpected volume load error: {:?}",
            r.log
        );
    }

    /// Step 5: opting into deep samples makes the VDB scanline render emit
    /// camera-distance volume samples that DeepMerge and DeepHoldout can
    /// interleave with ordinary flat/deep layers by true depth.
    #[test]
    fn step5_vdb_render_emits_deep_samples_for_deep_merge_and_holdout() {
        if !NodeKind::VdbIn.is_creatable() { return; } // gated in Master
        let path = std::path::Path::new("Comps/VDB Reference.noda");
        if !path.exists() { return; }
        let mut project = crate::model::Project::load(path).expect("VDB comp must load");
        project.format.width = 64;
        project.format.height = 36;
        let render = project
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ScanlineRender)
            .map(|n| n.id)
            .expect("VDB comp must contain a ScanlineRender");

        let mut flat_renderer = Renderer::new();
        let flat = flat_renderer
            .render(&project.graph, render, 0, &project.format)
            .expect("flat render");
        assert!(flat.deep.is_none(), "default ScanlineRender must stay flat");

        project
            .graph
            .node_mut(render)
            .unwrap()
            .param_mut("deep_samples")
            .unwrap()
            .value = Value::Bool(true);
        let mut renderer = Renderer::new();
        let deep = renderer
            .render(&project.graph, render, 0, &project.format)
            .expect("deep render");
        let frame = deep.deep.as_ref().expect("deep_samples must emit a DeepFrame");
        frame.validate().unwrap();
        let max_count = frame.counts.iter().copied().max().unwrap_or(0);
        assert!(max_count > 1, "volume must emit multiple deep samples per pixel: {max_count}");
        let offsets = frame.offsets();
        for p in 0..frame.counts.len() {
            for pair in frame.z[offsets[p]..offsets[p + 1]].windows(2) {
                assert!(pair[0] <= pair[1], "deep Z must be front-to-back");
            }
        }
        let mut diff = 0.0f64;
        for (a, b) in flat.px.iter().zip(&deep.px) {
            for c in 0..4 {
                diff += (a[c] - b[c]).abs() as f64;
            }
        }
        assert!(
            diff / (flat.px.len() as f64 * 4.0) < 1e-4,
            "deep flatten drifted from the flat render: mean={}",
            diff / (flat.px.len() as f64 * 4.0)
        );

        // Place an opaque flat layer at a depth inside the volume and verify
        // that DeepMerge interleaves it with the volume samples by Z.
        let (lo, hi) = frame
            .z
            .iter()
            .copied()
            .filter(|z| z.is_finite())
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), z| (a.min(z), b.max(z)));
        assert!(hi > lo, "the VDB must span a finite depth range");
        let mid = (lo + hi) * 0.5;
        let bg = project.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        project.graph.node_mut(bg).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.9, 0.1, 0.1, 1.0]);
        let from_flat = project.graph.add_node(NodeKind::DeepFromFlat, [0.0, 0.0]);
        project
            .graph
            .node_mut(from_flat)
            .unwrap()
            .param_mut("default_z")
            .unwrap()
            .value = Value::Float(mid);
        project.graph.connect(bg, from_flat, 0).unwrap();
        let merge = project.graph.add_node(NodeKind::DeepMerge, [0.0, 0.0]);
        project.graph.connect(render, merge, 0).unwrap();
        project.graph.connect(from_flat, merge, 1).unwrap();

        let mut renderer = Renderer::new();
        let merged = renderer
            .render(&project.graph, merge, 0, &project.format)
            .expect("DeepMerge render");
        let m = merged.deep.as_ref().expect("DeepMerge must preserve the deep payload");
        m.validate().unwrap();
        let mut interleaved = 0usize;
        let offsets = m.offsets();
        for p in 0..m.counts.len() {
            let s = &m.z[offsets[p]..offsets[p + 1]];
            if s.iter().any(|&z| z < mid - 1e-3) && s.iter().any(|&z| z >= mid - 1e-3) {
                interleaved += 1;
            }
        }
        assert!(interleaved > 50, "expected volume samples on both sides of the layer: {interleaved}");
        assert!(
            !renderer.log.iter().any(|note| note.contains("does not support deep samples")),
            "unexpected deep fallback warning: {:?}",
            renderer.log
        );

        // DeepHoldout with the same mid-depth plane cuts only the rear samples.
        let holdout = project.graph.add_node(NodeKind::DeepHoldout, [0.0, 0.0]);
        project.graph.connect(render, holdout, 0).unwrap();
        project.graph.connect(from_flat, holdout, 1).unwrap();
        let mut renderer = Renderer::new();
        let cut = renderer
            .render(&project.graph, holdout, 0, &project.format)
            .expect("DeepHoldout render");
        let c = cut.deep.as_ref().expect("DeepHoldout must preserve the deep payload");
        let front = c.z.iter().filter(|&&z| z < mid - 1e-3).count();
        let back = c.z.iter().filter(|&&z| z >= mid - 1e-3).count();
        assert!(
            front > 0 && back == 0,
            "holdout at {mid} must keep only front samples: front={front}, back={back}"
        );

        // The VDB deep payload must survive a deep scanline EXR export.
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let exr = dir.join("noda_step5_vdb_deep.exr");
        crate::engine::output::write_still_display(
            &deep,
            exr.to_str().unwrap(),
            output::OutputFormat::Exr32,
            0.0,
            &DisplayEncode::Gamma(1.0),
        )
        .unwrap();
        let reloaded = deep_exr_io::load(exr.to_str().unwrap(), None, true).unwrap();
        let back = reloaded.deep.as_ref().expect("reloaded EXR must be deep");
        assert_eq!(back.counts, frame.counts);
        assert_eq!(back.z.len(), frame.z.len());
        assert_eq!(back.rgba.len(), frame.rgba.len());
        std::fs::remove_file(exr).unwrap();
    }

    /// The HDRI reference comp must light the sample cubes on both backends
    /// with the same baked irradiance data.
    #[test]
    fn hdri_reference_comp_lights_both_backends() {
        let _gpu_guard = scene::gpu::DEVICE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let path = std::path::Path::new("Comps/HDRI Reference.noda");
        if !path.exists() {
            return;
        }
        let mut project = crate::model::Project::load(path).expect("HDRI comp must load");
        project.format.width = 160;
        project.format.height = 90;
        let render = project
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ScanlineRender)
            .map(|n| n.id)
            .expect("HDRI comp must contain a ScanlineRender");
        let cpu = Renderer::new()
            .render(&project.graph, render, 0, &project.format)
            .expect("CPU HDRI render must succeed");
        let lit = cpu
            .px
            .iter()
            .filter(|p| p[0] > 0.05 || p[1] > 0.05 || p[2] > 0.05)
            .count();
        assert!(lit > 100, "HDRI must light visible geometry: {lit}");

        if let Some(node) = project.graph.nodes.iter_mut().find(|n| n.id == render) {
            let param = node
                .params
                .iter_mut()
                .find(|p| p.key == "backend")
                .expect("migrated backend parameter");
            param.value = crate::model::param::Value::Enum(1);
        }
        let gpu = Renderer::new()
            .render(&project.graph, render, 0, &project.format)
            .expect("GPU HDRI render must succeed");
        let mut total = 0.0f64;
        for (a, b) in cpu.px.iter().zip(gpu.px.iter()) {
            for channel in 0..4 {
                total += (a[channel] - b[channel]).abs() as f64;
            }
        }
        let mean = total / (160.0 * 90.0 * 4.0);
        // The environment diffuse path already has a small raster/wgpu normal
        // interpolation difference. Approximate IBL reflections amplify it a
        // little, but both backends must still agree on the same lit scene.
        assert!(mean < 0.11, "GPU HDRI comp drifted from CPU by {mean}");
    }

    /// The same VDB comp must render through the NanoVDB/wgpu path when the
    /// GPU backend is selected, staying close to the deterministic CPU frame.
    #[test]
    fn vdb_reference_comp_renders_on_the_gpu_backend() {
        let _gpu_guard = scene::gpu::DEVICE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let path = std::path::Path::new("Comps/VDB Reference.noda");
        if !path.exists() {
            return;
        }
        let mut project = crate::model::Project::load(path).expect("VDB comp must load");
        project.format.width = 160;
        project.format.height = 90;
        let render = project
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ScanlineRender)
            .map(|n| n.id)
            .expect("VDB comp must contain a ScanlineRender");
        let cpu = Renderer::new()
            .render(&project.graph, render, 0, &project.format)
            .expect("CPU VDB render must succeed");
        if let Some(node) = project.graph.nodes.iter_mut().find(|n| n.id == render) {
            if let Some(param) = node.params.iter_mut().find(|p| p.key == "backend") {
                param.value = crate::model::param::Value::Int(1);
            }
        }
        let gpu = Renderer::new()
            .render(&project.graph, render, 0, &project.format)
            .expect("GPU VDB render must succeed");
        assert_eq!((gpu.w, gpu.h), (160, 90));
        let mut total = 0.0f64;
        for (a, b) in cpu.px.iter().zip(gpu.px.iter()) {
            for channel in 0..4 {
                total += (a[channel] - b[channel]).abs() as f64;
            }
        }
        let mean = total / (160.0 * 90.0 * 4.0);
        assert!(mean < 0.05, "GPU VDB comp drifted from CPU by {mean}");
    }

    /// Optional playback regression for a user-supplied VDB sequence. Set
    /// `NODA_TEST_VDB_SEQUENCE` to a `#` pattern such as `shot_#.vdb`; the test
    /// renders consecutive frames on both backends. `NODA_TEST_VDB_FRAMES`
    /// defaults to 13. Without the sequence env var it is a no-op.
    #[test]
    fn external_vdb_sequence_plays_without_panicking() {
        let _gpu_guard = scene::gpu::DEVICE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Ok(pattern) = std::env::var("NODA_TEST_VDB_SEQUENCE") else {
            return;
        };
        let path = std::path::Path::new("Comps/VDB Reference.noda");
        if !path.exists() {
            return;
        }
        let frames = std::env::var("NODA_TEST_VDB_FRAMES")
            .ok()
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or(13)
            .max(1);
        let mut project = crate::model::Project::load(path).expect("VDB comp must load");
        project.format.width = 160;
        project.format.height = 90;
        let render = project
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ScanlineRender)
            .map(|n| n.id)
            .expect("VDB comp must contain a ScanlineRender");
        for node in &mut project.graph.nodes {
            if node.kind != NodeKind::VdbIn {
                continue;
            }
            for (key, value) in [
                ("path", crate::model::Value::Text(pattern.clone())),
                ("sequence", crate::model::Value::Bool(true)),
                ("seq_first", crate::model::Value::Int(0)),
                ("seq_last", crate::model::Value::Int(130)),
                ("seq_step", crate::model::Value::Int(1)),
                ("seq_start", crate::model::Value::Int(0)),
            ] {
                if let Some(param) = node.param_mut(key) {
                    param.value = value;
                }
            }
        }

        for backend in [0, 1] {
            if let Some(node) = project.graph.nodes.iter_mut().find(|n| n.id == render) {
                if let Some(param) = node.param_mut("backend") {
                    param.value = crate::model::Value::Int(backend);
                }
            }
            let mut renderer = Renderer::new();
            for frame in 0..frames {
                println!("rendering backend {backend} frame {frame}");
                let image = renderer
                    .render(&project.graph, render, frame, &project.format)
                    .unwrap_or_else(|| panic!("backend {backend} frame {frame} returned no image"));
                assert_eq!((image.w, image.h), (160, 90));
            }
        }
    }

    /// The 3D Projector comp must survive a round trip and visibly replace the
    /// card's own colours with the checker plate through the projector lens.
    #[test]
    fn projector_reference_comp_loads_and_renders() {
        let path = std::path::Path::new("Comps/3D Projector.noda");
        if !path.exists() {
            return;
        }
        let mut project = crate::model::Project::load(path).expect("projector comp must load");
        project.format.width = 320;
        project.format.height = 180;
        let render = project
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ScanlineRender)
            .map(|n| n.id)
            .expect("projector comp must contain a ScanlineRender");

        let img = Renderer::new()
            .render(&project.graph, render, 0, &project.format)
            .expect("projector comp must render");
        let projected = img.px.iter().any(|p| {
            p[3] > 0.9
                && ((p[1] > p[0] + 0.2 && p[2] > p[0] + 0.2)
                    || (p[0] > p[1] + 0.2 && p[2] > p[1] + 0.2))
        });
        assert!(projected, "projected cyan/magenta checker is missing from the render");
    }

    #[test]
    fn speck_renders_the_key_from_its_pfg_and_clean_plate_inputs() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let fg = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let pfg = g.add_node(NodeKind::Background, [0.0, 100.0]);
        let clean = g.add_node(NodeKind::Background, [0.0, 200.0]);
        let speck = g.add_node(NodeKind::Speck, [200.0, 100.0]);

        for id in [fg, pfg, clean] {
            g.node_mut(id).unwrap().param_mut("color").unwrap().value =
                Value::Color([0.0, 1.0, 0.0, 1.0]);
        }
        g.node_mut(speck).unwrap().param_mut("screenType").unwrap().value = Value::Enum(0);
        g.node_mut(speck).unwrap().param_mut("show").unwrap().value = Value::Enum(3);
        g.connect(fg, speck, 0).unwrap();
        g.connect(pfg, speck, 1).unwrap();
        g.connect(clean, speck, 2).unwrap();

        let screen = Renderer::new().render(&g, speck, 1, &fmt).unwrap();
        assert!(screen.pixel_at(0, 0)[0] < 0.001);

        g.node_mut(pfg).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 0.0, 0.0, 1.0]);
        let foreground = Renderer::new().render(&g, speck, 1, &fmt).unwrap();
        assert!(foreground.pixel_at(0, 0)[0] > 0.999);
    }

    #[test]
    fn speck_combined_matte_keeps_the_foreground_and_drops_the_screen() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let fg = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let clean = g.add_node(NodeKind::Background, [0.0, 100.0]);
        let speck = g.add_node(NodeKind::Speck, [200.0, 0.0]);

        for id in [fg, clean] {
            g.node_mut(id).unwrap().param_mut("color").unwrap().value =
                Value::Color([0.0, 1.0, 0.0, 1.0]);
        }
        g.node_mut(speck).unwrap().param_mut("screenType").unwrap().value = Value::Enum(0);
        g.node_mut(speck).unwrap().param_mut("show").unwrap().value = Value::Enum(6);
        g.connect(fg, speck, 0).unwrap();
        g.connect(clean, speck, 2).unwrap();

        let screen = Renderer::new().render(&g, speck, 1, &fmt).unwrap();
        assert!(screen.pixel_at(0, 0)[0] < 0.001, "pure screen must be transparent");

        g.node_mut(fg).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 0.0, 0.0, 1.0]);
        let foreground = Renderer::new().render(&g, speck, 1, &fmt).unwrap();
        assert!(foreground.pixel_at(0, 0)[0] > 0.999, "foreground became transparent");
    }

    #[test]
    fn speck_pick_uses_the_screen_colour_not_the_c_clip() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let fg = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let clean = g.add_node(NodeKind::Background, [0.0, 100.0]);
        let speck = g.add_node(NodeKind::Speck, [200.0, 0.0]);

        // The C clip is red, which would never key a green screen. Pick mode
        // must instead use the green Screen Colour parameter as its reference.
        g.node_mut(fg).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.0, 1.0, 0.0, 1.0]);
        g.node_mut(clean).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 0.0, 0.0, 1.0]);
        {
            let node = g.node_mut(speck).unwrap();
            node.param_mut("screenType").unwrap().value = Value::Enum(keying::SPECK_SCREEN_PICK);
            node.param_mut("color").unwrap().value = Value::Color([0.0, 1.0, 0.0, 1.0]);
            node.param_mut("show").unwrap().value = Value::Enum(6);
        }
        g.connect(fg, speck, 0).unwrap();
        g.connect(clean, speck, 2).unwrap();

        let screen = Renderer::new().render(&g, speck, 1, &fmt).unwrap();
        assert!(screen.pixel_at(0, 0)[0] < 0.001, "green screen must be transparent");

        g.node_mut(fg).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 0.0, 0.0, 1.0]);
        let foreground = Renderer::new().render(&g, speck, 1, &fmt).unwrap();
        assert!(
            foreground.pixel_at(0, 0)[0] > 0.999,
            "Pick mode used the C clip instead of Screen Colour"
        );
    }

    #[test]
    fn speckcolor_renders_a_clean_plate_from_its_source() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let plate = g.add_node(NodeKind::SpeckColor, [200.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.0, 1.0, 0.0, 1.0]);
        g.node_mut(plate).unwrap().param_mut("screenType").unwrap().value = Value::Enum(0);
        g.connect(source, plate, 0).unwrap();

        let img = Renderer::new().render(&g, plate, 1, &fmt).unwrap();
        assert!(img.pixel_at(0, 0)[1] > 0.9, "green plate should survive");
        assert_eq!(img.pixel_at(0, 0)[3], 1.0);
    }

    #[test]
    fn cache_evicts_oldest_when_budget_exceeded() {
        // Each 4x4 image is 256 bytes; the second insert must evict the first.
        let mut r = Renderer::with_limits(300, 300);
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let fmt = tiny_format();

        assert!(r.render(&g, id, 1, &fmt).is_some());
        assert!(r.cache.contains_key(&(id, 1, 4, 4)));
        assert!(r.render(&g, id, 2, &fmt).is_some());

        assert!(!r.cache.contains_key(&(id, 1, 4, 4)));
        assert!(r.cache.contains_key(&(id, 2, 4, 4)));
        assert!(r.cache_bytes <= 300);
    }

    #[test]
    fn expression_failure_is_logged_and_surfaced_to_the_status() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Blur, [0.0, 0.0]);
        g.node_mut(id).unwrap().name = "WatchedBlur".into();
        {
            let p = g.node_mut(id).unwrap().param_mut("radius").unwrap();
            p.expression = Some("1 / 0".into());
            p.expression_language = ExpressionLanguage::Python;
        }

        let mut r = Renderer::new();
        assert!(r.render(&g, id, 7, &fmt).is_some(), "render uses the fallback");

        let log = r.log.join("\n");
        assert!(log.contains("Python expression error"), "{log}");
        assert!(log.contains("WatchedBlur"), "{log}");
        assert!(log.contains("1 / 0"), "{log}");
        let surfaced = r
            .take_last_expression_error()
            .expect("the UI must receive the newest failure");
        assert!(surfaced.contains("ZeroDivisionError"));
        assert!(r.take_last_expression_error().is_none());
    }

    #[test]
    fn native_and_python_expression_renders_are_deterministic() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let ramp = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let blur = g.add_node(NodeKind::Blur, [100.0, 0.0]);
        g.connect(ramp, blur, 0).unwrap();

        {
            let p = g.node_mut(blur).unwrap().param_mut("radius").unwrap();
            p.expression = Some("clamp(frame, 1, 4)".into());
            p.expression_language = ExpressionLanguage::Native;
        }
        let native_a = Renderer::new().render(&g, blur, 5, &fmt).unwrap();
        let native_b = Renderer::new().render(&g, blur, 5, &fmt).unwrap();
        assert_eq!(native_a.px, native_b.px);

        {
            let p = g.node_mut(blur).unwrap().param_mut("radius").unwrap();
            p.expression = Some("min(frame, 4)".into());
            p.expression_language = ExpressionLanguage::Python;
        }
        let python_a = Renderer::new().render(&g, blur, 5, &fmt).unwrap();
        let python_b = Renderer::new().render(&g, blur, 5, &fmt).unwrap();
        assert_eq!(python_a.px, python_b.px);
    }

    #[test]
    fn mask_reduces_an_effect_to_a_fraction() {
        let fmt = tiny_format();
        let mut plain = Graph::new();
        let ramp = plain.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let blur = plain.add_node(NodeKind::Blur, [100.0, 0.0]);
        plain.node_mut(blur).unwrap().set_f("radius", 8.0);
        plain.connect(ramp, blur, 0).unwrap();
        let unmasked = Renderer::new().render(&plain, blur, 1, &fmt).unwrap();

        let mut masked_graph = plain.clone();
        let mask = masked_graph.add_node(NodeKind::Background, [0.0, 200.0]);
        masked_graph.node_mut(mask).unwrap().param_mut("color").unwrap().value =
            crate::model::Value::Color([0.0, 0.0, 0.0, 0.5]);
        masked_graph.connect(mask, blur, 1).unwrap();
        let masked = Renderer::new()
            .render(&masked_graph, blur, 1, &fmt)
            .unwrap();

        let baseline = masked_graph.node(ramp).unwrap();
        let _ = baseline;
        assert_ne!(masked.pixel_at(0, 0), unmasked.pixel_at(0, 0));
        assert!(masked.pixel_at(0, 0)[3] > 0.0);
    }

    #[test]
    fn strength_blends_node_result_with_its_input() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            crate::model::Value::Color([0.0, 0.0, 0.0, 1.0]);
        let invert = g.add_node(NodeKind::Invert, [100.0, 0.0]);
        g.connect(source, invert, 0).unwrap();

        let full = Renderer::new().render(&g, invert, 1, &fmt).unwrap();
        g.node_mut(invert).unwrap().set_f("strength", 0.0);
        let none = Renderer::new().render(&g, invert, 1, &fmt).unwrap();
        let untouched = Renderer::new().render(&g, source, 1, &fmt).unwrap();

        assert!(full.pixel_at(0, 0)[0] > 0.9);
        assert_eq!(none.pixel_at(0, 0), untouched.pixel_at(0, 0));
    }

    #[test]
    fn colour_operators_leave_alpha_untouched() {
        let fmt = tiny_format();
        let kinds = [
            NodeKind::Add,
            NodeKind::Brightness,
            NodeKind::ContrastLum,
            NodeKind::ContrastRGB,
            NodeKind::Gamma,
            NodeKind::Invert,
            NodeKind::Fade,
            NodeKind::Compress,
            NodeKind::Clamp,
            NodeKind::AdjustHSV,
            NodeKind::ColorCorrect,
            NodeKind::ColorSpace,
            NodeKind::Grade,
            NodeKind::Saturation,
        ];
        for kind in kinds {
            let mut g = Graph::new();
            let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
            g.node_mut(source).unwrap().param_mut("color").unwrap().value =
                Value::Color([0.12, 0.24, 0.36, 0.5]);
            let id = g.add_node(kind, [100.0, 0.0]);
            g.connect(source, id, 0).unwrap();
            {
                let node = g.node_mut(id).unwrap();
                if kind == NodeKind::Fade {
                    node.set_f("amount", 0.25);
                    node.param_mut("color").unwrap().value = Value::Color([1.0, 0.0, 0.0, 1.0]);
                }
                if kind == NodeKind::Grade {
                    // Non-identity alpha controls must still leave alpha alone.
                    for key in [
                        "black_point",
                        "white_point",
                        "lift",
                        "gain",
                        "multiply",
                        "offset",
                        "gamma",
                    ] {
                        if let Some(p) = node.param_mut(key) {
                            if let Value::Color(mut c) = p.value {
                                c[3] = 2.0;
                                p.value = Value::Color(c);
                            }
                        }
                    }
                }
            }
            let out = Renderer::new().render(&g, id, 1, &fmt).unwrap();
            let src = Renderer::new().render(&g, source, 1, &fmt).unwrap();
            let got = out.pixel_at(0, 0)[3];
            let want = src.pixel_at(0, 0)[3];
            assert!(
                (got - want).abs() < 1e-5,
                "{:?} changed alpha: {} -> {}",
                kind,
                want,
                got
            );
        }
    }

    #[test]
    fn defocus_uses_z_input_only_when_connected() {
        let fmt = Format {
            width: 32,
            height: 16,
            ..Format::default()
        };
        let variance = |img: &Image, x0: usize, x1: usize| -> f32 {
            let mut sum = 0.0;
            let mut sum_sq = 0.0;
            let mut count = 0usize;
            for y in 0..fmt.height as usize {
                for x in x0..x1 {
                    let v = img.pixel_at(x, y)[0];
                    sum += v;
                    sum_sq += v * v;
                    count += 1;
                }
            }
            let mean = sum / count as f32;
            (sum_sq / count as f32 - mean * mean).max(0.0)
        };

        let mut g = Graph::new();
        let checker = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        g.node_mut(checker).unwrap().set_f("size", 4.0);
        let z = g.add_node(NodeKind::Ramp, [0.0, 200.0]);
        let defocus = g.add_node(NodeKind::Defocus, [200.0, 0.0]);
        g.connect(checker, defocus, 0).unwrap();
        {
            let n = g.node_mut(defocus).unwrap();
            n.set_f("radius", 4.0);
            n.set_f("focus", 0.02);
            n.set_f("range", 0.04);
            n.param_mut("depth").unwrap().value = crate::model::Value::Enum(1);
        }

        let uniform = Renderer::new().render(&g, defocus, 1, &fmt).unwrap();
        let uniform_left = variance(&uniform, 0, 16);
        let uniform_right = variance(&uniform, 16, 32);
        assert!(
            (uniform_left - uniform_right).abs() < 0.02,
            "without a Z input the whole frame should blur uniformly"
        );

        g.connect(z, defocus, 1).unwrap();
        let depth = Renderer::new().render(&g, defocus, 1, &fmt).unwrap();
        assert!(
            variance(&depth, 0, 16) > variance(&depth, 16, 32) * 1.5,
            "the near half should stay sharper than the far half"
        );
    }

    #[test]
    fn null_node_passes_its_input_through() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            crate::model::Value::Color([0.2, 0.4, 0.6, 1.0]);
        let null = g.add_node(NodeKind::Null, [100.0, 0.0]);
        g.connect(source, null, 0).unwrap();

        let direct = Renderer::new().render(&g, source, 1, &fmt).unwrap();
        let via_null = Renderer::new().render(&g, null, 1, &fmt).unwrap();
        assert_eq!(direct.pixel_at(1, 1), via_null.pixel_at(1, 1));
    }

    #[test]
    fn viewer_node_passes_its_input_through() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            crate::model::Value::Color([0.2, 0.4, 0.6, 1.0]);
        let viewer = g.add_node(NodeKind::Viewer, [100.0, 0.0]);
        g.connect(source, viewer, 0).unwrap();

        let direct = Renderer::new().render(&g, source, 1, &fmt).unwrap();
        let via_viewer = Renderer::new().render(&g, viewer, 1, &fmt).unwrap();
        assert_eq!(direct.pixel_at(1, 1), via_viewer.pixel_at(1, 1));
    }

    #[test]
    fn switch_selects_keyed_input_with_stepped_timing() {
        use crate::model::{Interp, Value};

        let fmt = tiny_format();
        let mut g = Graph::new();
        let red = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(red).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 0.0, 0.0, 1.0]);
        let blue = g.add_node(NodeKind::Background, [0.0, 100.0]);
        g.node_mut(blue).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.0, 0.0, 1.0, 1.0]);
        let switch = g.add_node(NodeKind::Switch, [200.0, 0.0]);
        g.connect(red, switch, 0).unwrap();
        g.connect(blue, switch, 1).unwrap();

        let p = g.node_mut(switch).unwrap().param_mut("which").unwrap();
        p.set_key(1.0, Value::Int(0), Interp::Linear);
        p.set_key(10.0, Value::Int(1), Interp::Linear);

        let mut r = Renderer::new();
        let before = r.render(&g, switch, 9, &fmt).unwrap();
        let after = r.render(&g, switch, 10, &fmt).unwrap();
        assert_eq!(before.pixel_at(1, 1), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(after.pixel_at(1, 1), [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn switch_renders_a_high_zero_based_input() {
        use crate::model::Value;
        let fmt = tiny_format();
        let mut g = Graph::new();
        let green = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(green).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.0, 1.0, 0.0, 1.0]);
        let switch = g.add_node(NodeKind::Switch, [200.0, 0.0]);
        g.node_mut(switch).unwrap().set_switch_inputs(12);
        g.connect(green, switch, 11).unwrap();
        g.node_mut(switch).unwrap().param_mut("which").unwrap().value = Value::Int(11);

        let out = Renderer::new().render(&g, switch, 1, &fmt).unwrap();
        assert_eq!(out.pixel_at(1, 1), [0.0, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn roto_node_renders_layered_matte_through_the_renderer() {
        let fmt = Format {
            width: 64,
            height: 64,
            fps: 24.0,
            start: 0,
            end: 0,
        };
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Roto, [0.0, 0.0]);
        roto::add_shape(g.node_mut(id).unwrap(), 0, "Bezier");
        let out = Renderer::new().render(&g, id, 0, &fmt).unwrap();
        assert!(out.pixel_at(32, 32)[3] > 0.5);
        assert!(out.pixel_at(0, 0)[3] < 0.5);
        assert_eq!(RotoShapeData::default().layer, "Layer 1");
    }

    #[test]
    fn roto_output_format_can_follow_the_source_or_use_custom_dimensions() {
        use crate::model::Value;

        let dir = std::env::temp_dir().join(format!("noda-roto-format-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("plate.png");
        let source = Image::filled(64, 32, [1.0, 0.0, 0.0, 1.0]);
        image::RgbaImage::from_raw(64, 32, source.to_rgba8(0.0, 1.0, 0))
            .unwrap()
            .save(&path)
            .unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file)
            .unwrap()
            .set_text("path", &path.to_string_lossy());
        let roto = g.add_node(NodeKind::Roto, [200.0, 0.0]);
        g.connect(file, roto, 0).unwrap();
        let node = g.node_mut(roto).unwrap();
        node.param_mut("shapes").unwrap().value = Value::Text("[]".into());
        node.param_mut("layers").unwrap().value = Value::Text("[]".into());

        let project = Format {
            width: 1920,
            height: 1080,
            ..Format::default()
        };
        let mut renderer = Renderer::new();
        let project_out = renderer.render(&g, roto, 1, &project).unwrap();
        assert_eq!((project_out.w, project_out.h), (1920, 1080));

        g.node_mut(roto).unwrap().param_mut("output_format").unwrap().value =
            Value::Enum(roto::OUTPUT_FORMAT_INPUT);
        renderer.clear();
        let input_out = renderer.render(&g, roto, 1, &project).unwrap();
        assert_eq!((input_out.w, input_out.h), (64, 32));
        assert!(input_out.pixel_at(32, 16)[0] > 0.9, "Input mode keeps the plate");

        let node = g.node_mut(roto).unwrap();
        node.param_mut("output_format").unwrap().value = Value::Enum(roto::OUTPUT_FORMAT_CUSTOM);
        node.param_mut("output_width").unwrap().value = Value::Int(32);
        node.param_mut("output_height").unwrap().value = Value::Int(16);
        renderer.clear();
        let custom_out = renderer.render(&g, roto, 1, &project).unwrap();
        assert_eq!((custom_out.w, custom_out.h), (32, 16));
        assert!(custom_out.pixel_at(16, 8)[0] > 0.9, "Custom mode fits the plate");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mask_gates_a_source_alpha() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            crate::model::Value::Color([1.0, 0.0, 0.0, 1.0]);
        let mask = g.add_node(NodeKind::Background, [100.0, 0.0]);
        g.node_mut(mask).unwrap().param_mut("color").unwrap().value =
            crate::model::Value::Color([0.0, 0.0, 0.0, 0.25]);
        g.connect(mask, source, NodeKind::Background.mask_slot())
            .unwrap();

        let out = Renderer::new().render(&g, source, 1, &fmt).unwrap();
        let p = out.pixel_at(1, 1);
        assert!((p[3] - 0.25).abs() < 1e-6);
        assert!((p[0] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn mask_channel_and_invert_change_the_result() {
        use crate::model::Value;

        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.0, 0.0, 1.0, 1.0]);
        let invert = g.add_node(NodeKind::Invert, [100.0, 0.0]);
        g.connect(source, invert, 0).unwrap();
        let mask = g.add_node(NodeKind::Background, [0.0, 100.0]);
        g.node_mut(mask).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 0.0, 0.0, 0.25]);
        g.connect(mask, invert, NodeKind::Invert.mask_slot()).unwrap();

        let alpha = Renderer::new().render(&g, invert, 1, &fmt).unwrap();
        assert!((alpha.pixel_at(0, 0)[0] - 0.25).abs() < 1e-6);

        g.node_mut(invert)
            .unwrap()
            .param_mut("mask_channel")
            .unwrap()
            .value = Value::Enum(1);
        let red = Renderer::new().render(&g, invert, 1, &fmt).unwrap();
        assert!((red.pixel_at(0, 0)[0] - 1.0).abs() < 1e-6);

        g.node_mut(invert)
            .unwrap()
            .param_mut("mask_channel")
            .unwrap()
            .value = Value::Enum(0);
        g.node_mut(invert)
            .unwrap()
            .param_mut("mask_invert")
            .unwrap()
            .value = Value::Bool(true);
        let inverted = Renderer::new().render(&g, invert, 1, &fmt).unwrap();
        assert!((inverted.pixel_at(0, 0)[0] - 0.75).abs() < 1e-6);
    }

    #[test]
    fn roto_shape_drives_a_downstream_mask() {
        use crate::model::{MaskPoint, Value};

        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 1.0, 1.0, 1.0]);
        let invert = g.add_node(NodeKind::Invert, [100.0, 0.0]);
        g.connect(source, invert, 0).unwrap();

        let roto = g.add_node(NodeKind::Roto, [0.0, 100.0]);
        roto::add_shape(g.node_mut(roto).unwrap(), 0, "Bezier 1");
        g.node_mut(roto).unwrap().set_f("softness", 0.0);
        g.node_mut(roto).unwrap().set_points(
            "points",
            vec![
                MaskPoint::linear([0.0, 0.0], 0.0),
                MaskPoint::linear([0.5, 0.0], 0.0),
                MaskPoint::linear([0.5, 1.0], 0.0),
                MaskPoint::linear([0.0, 1.0], 0.0),
            ],
        );
        g.connect(roto, invert, NodeKind::Invert.mask_slot()).unwrap();

        let out = Renderer::new().render(&g, invert, 1, &fmt).unwrap();
        assert!(out.pixel_at(0, 2)[0] < 0.1, "masked side is inverted");
        assert!(out.pixel_at(3, 2)[0] > 0.9, "unmasked side keeps the source");
    }

    #[test]
    fn roto_mask_uses_the_masked_nodes_output_format() {
        use crate::model::{MaskPoint, Value};

        // The project format is deliberately different from the branch that
        // actually carries the effect, as in a Merge over a reformatted plate.
        let fmt = Format {
            width: 32,
            height: 16,
            ..Format::default()
        };
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 1.0, 1.0, 1.0]);
        let reformat = g.add_node(NodeKind::Reformat, [100.0, 0.0]);
        g.node_mut(reformat).unwrap().param_mut("width").unwrap().value =
            Value::Int(16);
        g.node_mut(reformat).unwrap().param_mut("height").unwrap().value =
            Value::Int(8);
        g.connect(source, reformat, 0).unwrap();
        let invert = g.add_node(NodeKind::Invert, [200.0, 0.0]);
        g.connect(reformat, invert, 0).unwrap();

        let roto = g.add_node(NodeKind::Roto, [0.0, 100.0]);
        roto::add_shape(g.node_mut(roto).unwrap(), 0, "Bezier 1");
        g.node_mut(roto).unwrap().set_f("softness", 0.0);
        g.node_mut(roto).unwrap().set_points(
            "points",
            vec![
                MaskPoint::linear([0.25, 0.25], 0.0),
                MaskPoint::linear([0.75, 0.25], 0.0),
                MaskPoint::linear([0.75, 0.75], 0.0),
                MaskPoint::linear([0.25, 0.75], 0.0),
            ],
        );
        g.connect(roto, invert, NodeKind::Invert.mask_slot())
            .unwrap();

        let out = Renderer::new().render(&g, invert, 1, &fmt).unwrap();
        assert_eq!((out.w, out.h), (16, 8));
        // The matte is authored in the 16x8 result space. A 32x16 matte
        // sampled from its top-left corner would miss both of these pixels.
        assert!(out.pixel_at(6, 3)[0] < 0.1, "inside the Roto shape is inverted");
        assert!(out.pixel_at(14, 7)[0] > 0.9, "outside the Roto shape is untouched");
    }

    #[test]
    fn mask_combine_adds_and_subtracts_chained_mattes() {
        use crate::model::Value;

        let fmt = tiny_format();
        let mut g = Graph::new();
        let base = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(base).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.4, 0.4, 0.4, 0.4]);
        let mask = g.add_node(NodeKind::Background, [0.0, 100.0]);
        g.node_mut(mask).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.0, 0.0, 0.0, 0.25]);
        g.connect(mask, base, NodeKind::Background.mask_slot()).unwrap();

        let multiply = Renderer::new().render(&g, base, 1, &fmt).unwrap();
        assert!((multiply.pixel_at(0, 0)[3] - 0.1).abs() < 1e-6);

        g.node_mut(base)
            .unwrap()
            .param_mut("mask_combine")
            .unwrap()
            .value = Value::Enum(1);
        let add = Renderer::new().render(&g, base, 1, &fmt).unwrap();
        assert!((add.pixel_at(0, 0)[3] - 0.65).abs() < 1e-6);

        g.node_mut(base)
            .unwrap()
            .param_mut("mask_combine")
            .unwrap()
            .value = Value::Enum(2);
        let subtract = Renderer::new().render(&g, base, 1, &fmt).unwrap();
        assert!((subtract.pixel_at(0, 0)[3] - 0.15).abs() < 1e-6);
    }

    #[test]
    fn cache_keys_include_resolution() {
        let mut r = Renderer::with_limits(2 * 1024 * 1024, 2 * 1024 * 1024);
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Background, [0.0, 0.0]);

        let small = r.render(&g, id, 5, &tiny_format()).unwrap();
        let big_fmt = Format {
            width: 8,
            height: 8,
            ..Format::default()
        };
        let big = r.render(&g, id, 5, &big_fmt).unwrap();

        assert_eq!((small.w, small.h), (4, 4));
        assert_eq!((big.w, big.h), (8, 8));
        assert!(r.cache.contains_key(&(id, 5, 4, 4)));
        assert!(r.cache.contains_key(&(id, 5, 8, 8)));
    }

    #[test]
    fn cache_hit_refreshes_recency() {
        // Room for two 256-byte images; touching frame 1 should make frame 2
        // the victim when frame 3 arrives.
        let mut r = Renderer::with_limits(600, 600);
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let fmt = tiny_format();

        r.render(&g, id, 1, &fmt);
        r.render(&g, id, 2, &fmt);
        r.render(&g, id, 1, &fmt); // touch frame 1
        r.render(&g, id, 3, &fmt);

        assert!(r.cache.contains_key(&(id, 1, 4, 4)));
        assert!(!r.cache.contains_key(&(id, 2, 4, 4)));
        assert!(r.cache.contains_key(&(id, 3, 4, 4)));
    }

    #[test]
    fn expand_path_supports_hash_and_printf_placeholders() {
        assert_eq!(expand_path("shot.####.png", 7), "shot.0007.png");
        assert_eq!(expand_path("shot.%03d.exr", 42), "shot.042.exr");
        assert_eq!(expand_path("plain.png", 42), "plain.png");
    }

    #[test]
    fn file_in_path_maps_sequence_frames_and_holds_the_ends() {
        use crate::model::Node;
        let mut node = Node::new(1, NodeKind::FileIn, "FileIn".into(), [0.0; 2]);
        for (key, value) in [
            ("path", Value::Text("shot.####.png".into())),
            ("sequence", Value::Bool(true)),
            ("seq_first", Value::Int(10)),
            ("seq_last", Value::Int(30)),
            ("seq_step", Value::Int(10)),
            ("seq_start", Value::Int(5)),
        ] {
            node.param_mut(key).unwrap().value = value;
        }
        assert_eq!(file_in_path(&node, 5), "shot.0010.png");
        assert_eq!(file_in_path(&node, 6), "shot.0020.png");
        assert_eq!(file_in_path(&node, 7), "shot.0030.png");
        assert_eq!(file_in_path(&node, 8), "shot.0030.png");
        assert_eq!(file_in_path(&node, 4), "shot.0010.png");
    }

    #[test]
    fn volume_path_maps_a_vdb_sequence_like_filein() {
        let volume = scene::CompiledVolume {
            node: 1,
            name: "Smoke".into(),
            path: "smoke_####.vdb".into(),
            sequence: true,
            seq_first: 10,
            seq_last: 30,
            seq_step: 10,
            seq_start: 5,
            grids: "*".into(),
            density_grid: "density".into(),
            emission_grid: "flames".into(),
            emission_mode: 0,
            emission_gain: 2.0,
            fire_intensity: 1.0,
            smoke: [0.18, 0.20, 0.24],
            fire: [1.0, 0.42, 0.09],
            temperature_grid: "temperature".into(),
            temperature_scale: 1.0,
            rgb_grids: [String::new(), String::new(), String::new()],
            density_threshold: 0.0,
            density_gamma: 1.0,
            density_scale: 55.0,
            density_mode: scene::volume::DensityNormalization::PerFramePeak,
            quality: scene::volume::VolumeQuality::Manual,
            solo: 0,
            lighting: 1.0,
            self_shadow: 1.0,
            anisotropy: 0.0,
            multi_scatter: 0.0,
            vector_grid: String::new(),
            velocity_streaks: 0.0,
            steps: 96,
            coordinate_system: 0,
            cache_frames: 3,
            scale: 1.0,
            placement: 0,
            reference_pivot: scene::Vec3::ZERO,
            parent: scene::Mat4::IDENTITY,
        };
        assert_eq!(volume_path(&volume, 5), "smoke_0010.vdb");
        assert_eq!(volume_path(&volume, 6), "smoke_0020.vdb");
        assert_eq!(volume_path(&volume, 8), "smoke_0030.vdb");
    }

    #[test]
    fn file_in_path_expands_a_directory_qualified_sequence_pattern() {
        use crate::model::Node;
        let mut node = Node::new(1, NodeKind::FileIn, "FileIn".into(), [0.0; 2]);
        for (key, value) in [
            (
                "path",
                Value::Text("F:/IntroCompo2026/BG/BG_########.exr".into()),
            ),
            ("sequence", Value::Bool(true)),
            ("seq_first", Value::Int(108000)),
            ("seq_last", Value::Int(108608)),
            ("seq_step", Value::Int(1)),
            ("seq_start", Value::Int(0)),
        ] {
            node.param_mut(key).unwrap().value = value;
        }
        assert_eq!(
            file_in_path(&node, 0),
            "F:/IntroCompo2026/BG/BG_00108000.exr"
        );
        assert_eq!(
            file_in_path(&node, 608),
            "F:/IntroCompo2026/BG/BG_00108608.exr"
        );
    }

    #[test]
    fn file_in_path_maps_tiff_and_dpx_patterns() {
        use crate::model::Node;
        let cases = [
            ("plate.####.tiff", "plate.0007.tiff"),
            ("scan.####.dpx", "scan.0007.dpx"),
        ];
        for (pattern, expected) in cases {
            let mut node = Node::new(1, NodeKind::FileIn, "FileIn".into(), [0.0; 2]);
            for (key, value) in [
                ("path", Value::Text(pattern.into())),
                ("sequence", Value::Bool(true)),
                ("seq_first", Value::Int(1)),
                ("seq_last", Value::Int(10)),
                ("seq_step", Value::Int(1)),
                ("seq_start", Value::Int(0)),
            ] {
                node.param_mut(key).unwrap().value = value;
            }
            assert_eq!(file_in_path(&node, 6), expected);
        }
    }

    #[test]
    fn transfer_functions_round_trip() {
        for c in [0.0, 0.02, 0.18, 0.5, 1.0] {
            let encoded = linear_to_srgb(c);
            assert!((srgb_to_linear(encoded) - c).abs() < 1e-5);
        }
    }

    #[test]
    fn sample_handles_edges_and_nan() {
        let img = Image::filled(2, 2, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(img.sample(f32::NAN, 0.0, false), [0.0; 4]);
        assert_eq!(img.sample(-10.0, 0.0, false), [0.0; 4]);
        assert_eq!(img.sample(0.0, 0.0, false), [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn tracker_output_map_follows_the_chosen_mode() {
        use crate::model::Interp;

        let dim = [64usize, 64usize];
        let mut g = Graph::new();
        let tracker = g.add_node(NodeKind::Tracking2D, [0.0, 0.0]);
        {
            let p = g.node_mut(tracker).unwrap().param_mut("points").unwrap();
            p.set_key(
                1.0,
                Value::Points(vec![MaskPoint::new([0.5, 0.5], 0.0)]),
                Interp::Linear,
            );
            p.set_key(
                2.0,
                Value::Points(vec![MaskPoint::new([0.625, 0.5], 0.0)]),
                Interp::Linear,
            );
        }
        let set = |g: &mut Graph, mode: usize| {
            g.node_mut(tracker).unwrap().param_mut("mode").unwrap().value =
                Value::Enum(mode);
        };

        // None: nothing is warped, so there is no map to draw through.
        set(&mut g, tracking::motion::NONE);
        assert!(tracker_output_map(g.node(tracker).unwrap(), 2.0, dim).is_none());

        // Path pushes the reference point onto its tracked position.
        set(&mut g, tracking::motion::PATH);
        let map = tracker_output_map(g.node(tracker).unwrap(), 2.0, dim).unwrap();
        let moved = map.apply([0.5, 0.5]);
        assert!((moved[0] - 0.625).abs() < 1e-3, "x = {}", moved[0]);
        assert!((moved[1] - 0.5).abs() < 1e-3, "y = {}", moved[1]);

        // Steady is the same transform backwards: the tracked point comes back
        // to the reference, which is where the stabilised picture puts it.
        set(&mut g, tracking::motion::STEADY);
        let map = tracker_output_map(g.node(tracker).unwrap(), 2.0, dim).unwrap();
        let back = map.apply([0.625, 0.5]);
        assert!((back[0] - 0.5).abs() < 1e-3, "x = {}", back[0]);
    }

    #[test]
    fn planar_tracker_separates_track_motion_from_image_output() {
        use crate::model::Interp;
        use tracking::planar_mode;

        let dim = [64usize, 64usize];
        let mut g = Graph::new();
        let tracker = g.add_node_named(NodeKind::PlanarTracker, "Plane".into(), [0.0, 0.0]);
        let quad = [
            [0.25f32, 0.25],
            [0.55, 0.25],
            [0.55, 0.55],
            [0.25, 0.55],
        ];
        let moved = quad.map(|p| [p[0] + 0.10, p[1]]);
        {
            let p = g.node_mut(tracker).unwrap().param_mut("points").unwrap();
            p.set_key(
                1.0,
                Value::Points(quad.iter().map(|p| MaskPoint::new(*p, 0.0)).collect()),
                Interp::Linear,
            );
            p.set_key(
                2.0,
                Value::Points(moved.iter().map(|p| MaskPoint::new(*p, 0.0)).collect()),
                Interp::Linear,
            );
        }
        g.node_mut(tracker)
            .unwrap()
            .param_mut("reference")
            .unwrap()
            .value = Value::Int(1);
        let set_mode = |g: &mut Graph, mode: usize| {
            g.node_mut(tracker).unwrap().param_mut("mode").unwrap().value = Value::Enum(mode);
        };
        // Track motion is always reference -> current, even when the image
        // output is reversed or disabled.
        for mode in [
            planar_mode::CORNER_PIN,
            planar_mode::STABILIZE,
            planar_mode::TRANSLATE,
            planar_mode::TRACK_ONLY,
        ] {
            set_mode(&mut g, mode);
            let map = tracker_motion_map(g.node(tracker).unwrap(), 2.0, dim).unwrap();
            let p = map.apply(quad[0]);
            assert!((p[0] - 0.35).abs() < 2e-3, "mode {} x = {}", mode, p[0]);
            assert!((p[1] - 0.25).abs() < 2e-3, "mode {} y = {}", mode, p[1]);
        }

        let mut img = Image::filled(64, 64, [1.0, 0.0, 0.0, 1.0]);
        for y in 0..64 {
            for x in 0..32 {
                img.px[y * 64 + x] = [0.0, 0.0, 1.0, 1.0];
            }
        }
        for (mode, warps) in [
            (planar_mode::CORNER_PIN, true),
            (planar_mode::STABILIZE, true),
            (planar_mode::TRANSLATE, true),
            (planar_mode::TRACK_ONLY, false),
        ] {
            set_mode(&mut g, mode);
            assert_eq!(
                tracker_output_map(g.node(tracker).unwrap(), 2.0, dim).is_some(),
                warps,
                "mode {}",
                mode
            );
            let out = planar_tracker_transform(&img, g.node(tracker).unwrap(), 2.0);
            if !warps {
                assert_eq!(out.pixel_at(16, 32), img.pixel_at(16, 32));
                assert_eq!(out.pixel_at(48, 32), img.pixel_at(48, 32));
            }
        }

        // Stabilize runs the plate backwards while Roto still moves forward.
        set_mode(&mut g, planar_mode::STABILIZE);
        let back = tracker_output_map(g.node(tracker).unwrap(), 2.0, dim)
            .unwrap()
            .apply(moved[0]);
        assert!((back[0] - 0.25).abs() < 2e-3, "x = {}", back[0]);
        let forward = tracker_motion_map(g.node(tracker).unwrap(), 2.0, dim)
            .unwrap()
            .apply(quad[0]);
        assert!((forward[0] - 0.35).abs() < 2e-3, "x = {}", forward[0]);
    }

    #[test]
    fn roto_track_paint_follows_a_track_only_planar_tracker() {
        use crate::engine::roto as roto_engine;
        use crate::model::Interp;

        let fmt = Format {
            width: 64,
            height: 64,
            fps: 24.0,
            start: 1,
            end: 2,
        };
        let mut g = Graph::new();
        let tracker = g.add_node_named(NodeKind::PlanarTracker, "Plane".into(), [0.0, 0.0]);
        let roto = g.add_node_named(NodeKind::Roto, "Roto1".into(), [100.0, 0.0]);
        let quad = [
            [0.25f32, 0.25],
            [0.55, 0.25],
            [0.55, 0.55],
            [0.25, 0.55],
        ];
        let moved = quad.map(|p| [p[0] + 0.10, p[1]]);
        {
            let p = g.node_mut(tracker).unwrap().param_mut("points").unwrap();
            p.set_key(
                1.0,
                Value::Points(quad.iter().map(|p| MaskPoint::new(*p, 0.0)).collect()),
                Interp::Linear,
            );
            p.set_key(
                2.0,
                Value::Points(moved.iter().map(|p| MaskPoint::new(*p, 0.0)).collect()),
                Interp::Linear,
            );
        }
        g.node_mut(tracker)
            .unwrap()
            .param_mut("mode")
            .unwrap()
            .value = Value::Enum(tracking::planar_mode::TRACK_ONLY);
        {
            let node = g.node_mut(roto).unwrap();
            node.set_text("track_node", "Plane");
            node.param_mut("track_enable").unwrap().value = Value::Bool(true);
            roto_engine::set_paint_tool(node, roto_engine::ITEM_BRUSH);
            node.param_mut("brush_size").unwrap().value = Value::Float(10.0);
            node.param_mut("brush_hardness").unwrap().value = Value::Float(1.0);
            roto_engine::append_paint_stamp(node, [0.30, 0.50], [64, 64], 1, false);
        }

        let mut renderer = Renderer::new();
        let img = renderer.render(&g, roto, 2, &fmt).unwrap();
        assert!(
            img.pixel_at(26, 32)[3] > 0.9,
            "paint should follow the tracked surface"
        );
        assert!(
            img.pixel_at(19, 32)[3] < 0.1,
            "paint should leave its authored position"
        );
    }

    #[test]
    fn tracker_keys_drive_path_and_steady_transforms() {
        use crate::model::Interp;
        let fmt = Format {
            width: 64,
            height: 64,
            ..Format::default()
        };
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        let tracker = g.add_node(NodeKind::Tracking2D, [100.0, 0.0]);
        g.connect(source, tracker, 0).unwrap();
        let p = g.node_mut(tracker).unwrap().param_mut("points").unwrap();
        p.set_key(1.0, Value::Points(vec![MaskPoint::new([0.5, 0.5], 0.0)]), Interp::Linear);
        p.set_key(2.0, Value::Points(vec![MaskPoint::new([0.625, 0.5], 0.0)]), Interp::Linear);

        let mut r = Renderer::new();
        let base = r.render(&g, source, 2, &fmt).unwrap();
        // A fresh tracker leaves its input alone; only an explicit output
        // mode moves the picture.
        let untouched = r.render(&g, tracker, 2, &fmt).unwrap();
        for (x, y) in [(12, 18), (30, 40), (51, 23)] {
            assert_eq!(untouched.pixel_at(x, y), base.pixel_at(x, y));
        }

        g.node_mut(tracker).unwrap().param_mut("mode").unwrap().value =
            Value::Enum(tracking::motion::PATH);
        r.clear();
        let path = r.render(&g, tracker, 2, &fmt).unwrap();
        let expected = ops::move2d(&base, 8.0, 0.0, false);
        for (x, y) in [(12, 18), (30, 40), (51, 23)] {
            assert_eq!(path.pixel_at(x, y), expected.pixel_at(x, y));
        }

        g.node_mut(tracker).unwrap().set_f("mode", 1.0);
        r.clear();
        let steady = r.render(&g, tracker, 2, &fmt).unwrap();
        let expected = ops::move2d(&base, -8.0, 0.0, false);
        assert_eq!(steady.pixel_at(30, 40), expected.pixel_at(30, 40));

        // "None" keeps the tracks but leaves the image alone.
        g.node_mut(tracker).unwrap().param_mut("mode").unwrap().value = Value::Enum(6);
        r.clear();
        let untouched = r.render(&g, tracker, 2, &fmt).unwrap();
        for (x, y) in [(12, 18), (30, 40), (51, 23)] {
            assert_eq!(untouched.pixel_at(x, y), base.pixel_at(x, y));
        }
    }

    #[test]
    fn transform_translation_is_stable_across_preview_scale() {
        let proxy_fmt = Format {
            width: 32,
            height: 32,
            ..Format::default()
        };
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        let transform = g.add_node(NodeKind::Transform, [100.0, 0.0]);
        g.connect(source, transform, 0).unwrap();
        g.node_mut(transform).unwrap().set_f("x", 8.0);

        let base = Renderer::new().render(&g, source, 1, &proxy_fmt).unwrap();
        let expected = ops::transform2d(&base, 4.0, 0.0, 1.0, 1.0, 0.0, 0.5, 0.5, false);
        let mut proxy = Renderer::new();
        proxy.set_preview_scale(0.5);
        let got = proxy.render(&g, transform, 1, &proxy_fmt).unwrap();
        for (x, y) in [(5, 9), (17, 21), (28, 3)] {
            assert_eq!(got.pixel_at(x, y), expected.pixel_at(x, y));
        }
    }

    #[test]
    fn affine_transform_measures_angle_in_pixel_space() {
        let img = Image::new(192, 108);
        let reference = [[0.5, 0.5], [0.6, 0.5]];
        // Same 19.2 px length, rotated to vertical in a 16:9 frame.
        let current = [[0.5, 0.5], [0.5, 0.5 + 19.2 / 108.0]];
        let dim = [img.w, img.h];
        let fit = tracking::fit_track_model(
            &to_pixel_points(&reference, dim),
            &to_pixel_points(&current, dim),
            dim,
            tracking::effective_model(4, 2),
        )
        .unwrap();
        // Two markers cannot pin an affine, so this must resolve to a
        // similarity that still maps both reference points onto their targets.
        for (r, c) in reference.iter().zip(&current) {
            let p = fit.apply([r[0] * 191.0, r[1] * 107.0]);
            assert!((p[0] - c[0] * 191.0).abs() < 0.5, "x = {}", p[0]);
            assert!((p[1] - c[1] * 107.0).abs() < 0.5, "y = {}", p[1]);
        }
    }

    #[test]
    fn affine_steady_parameters_invert_matchmove() {
        let dim = [100usize, 100usize];
        let reference = [[0.4, 0.4], [0.6, 0.4]];
        let current = [[0.45, 0.45], [0.65, 0.65]];
        let forward = tracking::fit_track_model(
            &to_pixel_points(&reference, dim),
            &to_pixel_points(&current, dim),
            dim,
            3,
        )
        .unwrap();
        let inverse = tracking::invert_homography(&forward.matrix).unwrap();
        let back = tracking::TrackModel {
            matrix: inverse,
            inliers: forward.inliers,
            total: forward.total,
        };
        // Matchmove followed by steady must return to the reference position.
        for p in reference {
            let px = [p[0] * 99.0, p[1] * 99.0];
            let moved = forward.apply(px);
            let returned = back.apply(moved);
            assert!((returned[0] - px[0]).abs() < 1e-3, "x = {}", returned[0]);
            assert!((returned[1] - px[1]).abs() < 1e-3, "y = {}", returned[1]);
        }
    }

    #[test]
    fn affine_steady_holds_a_moving_two_point_pattern() {
        use crate::model::Interp;

        let reference: [[f32; 2]; 2] = [[0.4, 0.4], [0.6, 0.4]];
        let current: [[f32; 2]; 2] = [[0.45, 0.45], [0.65, 0.65]];
        let mut source = Image::filled(100, 100, [0.0, 0.0, 0.0, 1.0]);
        for p in current {
            let px = (p[0] * 99.0).round() as isize;
            let py = (p[1] * 99.0).round() as isize;
            for y in py - 2..=py + 2 {
                for x in px - 2..=px + 2 {
                    if x >= 0 && x < 100 && y >= 0 && y < 100 {
                        source.px[y as usize * 100 + x as usize] = [1.0, 1.0, 1.0, 1.0];
                    }
                }
            }
        }

        let mut g = Graph::new();
        let tracker = g.add_node(NodeKind::Tracking2D, [0.0, 0.0]);
        let p = g.node_mut(tracker).unwrap().param_mut("points").unwrap();
        p.set_key(
            1.0,
            Value::Points(
                reference
                    .iter()
                    .map(|q| MaskPoint::new(*q, 0.0))
                    .collect(),
            ),
            Interp::Linear,
        );
        p.set_key(
            2.0,
            Value::Points(current.iter().map(|q| MaskPoint::new(*q, 0.0)).collect()),
            Interp::Linear,
        );
        g.node_mut(tracker).unwrap().set_f("mode", 3.0);
        let stabilized = tracking2d_transform(&source, g.node(tracker).unwrap(), 2.0);
        for p in reference {
            let x = (p[0] * 99.0).round() as usize;
            let y = (p[1] * 99.0).round() as usize;
            assert!(
                stabilized.pixel_at(x, y)[0] > 0.8,
                "stabilized point missing at {},{}",
                x,
                y
            );
        }
    }

    #[test]
    fn remove_jitter_maps_the_oscillation_onto_the_smoothed_path() {
        use crate::model::Interp;

        // The feature sits still, jumps up at frame 5, then returns.
        let ys = [0.50f32, 0.50, 0.50, 0.50, 0.56, 0.50, 0.50, 0.50, 0.50];
        let mut g = Graph::new();
        let tracker = g.add_node(NodeKind::Tracking2D, [0.0, 0.0]);
        {
            let p = g.node_mut(tracker).unwrap().param_mut("points").unwrap();
            for (i, y) in ys.iter().enumerate() {
                p.set_key(
                    i as f32 + 1.0,
                    Value::Points(vec![MaskPoint::new([0.5, *y], 0.0)]),
                    Interp::Linear,
                );
            }
        }
        let node = g.node_mut(tracker).unwrap();
        node.param_mut("mode").unwrap().value = Value::Enum(4);
        node.param_mut("jitter").unwrap().value = Value::Int(5);
        node.param_mut("model").unwrap().value = Value::Enum(0);

        let mut source = Image::filled(100, 100, [0.0, 0.0, 0.0, 1.0]);
        for y in 52..=60usize {
            for x in 46..=54usize {
                source.px[y * 100 + x] = [1.0, 1.0, 1.0, 1.0];
            }
        }

        let node = g.node(tracker).unwrap();
        // Smoothing frames 3..7 averages to 0.512, so the feature is pulled
        // back from 0.56 towards that path.
        let smoothed = tracking2d_transform(&source, node, 5.0);
        assert!(smoothed.pixel_at(50, 51)[0] > 0.5, "jitter was not removed");

        g.node_mut(tracker).unwrap().param_mut("mode").unwrap().value = Value::Enum(5);
        let node = g.node(tracker).unwrap();
        // Add Jitter pushes the feature further along its own deviation:
        // 2 * 0.56 - 0.512 = 0.608.
        let added = tracking2d_transform(&source, node, 5.0);
        assert!(added.pixel_at(50, 61)[0] > 0.5, "jitter was not added");
    }

    #[test]
    fn tracking2d_analysis_writes_one_key_per_analysed_frame() {
        let fmt = Format {
            width: 1920,
            height: 1080,
            fps: 24.0,
            start: 1,
            end: 4,
        };
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        let tracker = g.add_node(NodeKind::Tracking2D, [100.0, 0.0]);
        g.connect(source, tracker, 0).unwrap();
        let mut r = Renderer::new();
        let frames = r.analyze_tracker(&mut g, tracker, 1, 4, &fmt).unwrap();
        assert_eq!(frames, 3);
        let keys = &g.node(tracker).unwrap().param("points").unwrap().keys;
        assert_eq!(keys.len(), 4);
        assert_eq!(keys[0].frame, 1.0);
        assert_eq!(keys[3].frame, 4.0);
        assert_eq!(keys[0].interp, Interp::Linear);
    }

    #[test]
    fn camera_tracker3d_analysis_uses_hidden_matcher_defaults_and_writes_keys() {
        let fmt = Format {
            width: 320,
            height: 180,
            fps: 24.0,
            start: 1,
            end: 4,
        };
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        let tracker = g.add_node(NodeKind::CameraTracker3D, [100.0, 0.0]);
        g.connect(source, tracker, 0).unwrap();
        assert!(g.node(tracker).unwrap().param("pattern").is_none());
        assert!(g.node(tracker).unwrap().param("search").is_none());

        let mut r = Renderer::new();
        let frames = r.analyze_tracker(&mut g, tracker, 1, 4, &fmt).unwrap();
        assert_eq!(frames, 3);
        let node = g.node(tracker).unwrap();
        let keys = &node.param("points").unwrap().keys;
        assert_eq!(keys.len(), 4);
        assert_eq!(keys[0].frame, 1.0);
        assert_eq!(keys[3].frame, 4.0);
    }

    #[test]
    fn tracker_both_directions_writes_keys_before_and_after_the_reference() {
        for kind in [NodeKind::Tracking2D, NodeKind::CameraTracker3D] {
            let fmt = Format {
                width: 320,
                height: 180,
                fps: 24.0,
                start: 1,
                end: 5,
            };
            let mut g = Graph::new();
            let source = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
            let tracker = g.add_node(kind, [100.0, 0.0]);
            g.connect(source, tracker, 0).unwrap();
            {
                let p = g.node_mut(tracker).unwrap().param_mut("points").unwrap();
                p.set_key(
                    3.0,
                    Value::Points(vec![MaskPoint::new([0.5, 0.5], 0.0)]),
                    Interp::Linear,
                );
            }
            let mut r = Renderer::new();
            let backward = r
                .analyze_tracker_inner(&mut g, tracker, 3, 1, &fmt, None, |_, _, _, _| {})
                .unwrap();
            let forward = r
                .analyze_tracker_inner(&mut g, tracker, 3, 5, &fmt, None, |_, _, _, _| {})
                .unwrap();
            assert_eq!(backward, 2, "{kind:?} backward frames");
            assert_eq!(forward, 2, "{kind:?} forward frames");
            let keys = &g.node(tracker).unwrap().param("points").unwrap().keys;
            let frames: Vec<i32> = keys.iter().map(|k| k.frame as i32).collect();
            assert!(
                frames.contains(&1) && frames.contains(&3) && frames.contains(&5),
                "{kind:?} must key both directions: {frames:?}"
            );
        }
    }

    #[test]
    fn confidence_can_be_written_without_changing_analysed_positions() {
        let fmt = Format {
            width: 320,
            height: 180,
            fps: 24.0,
            start: 1,
            end: 3,
        };
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        let tracker = g.add_node(NodeKind::Tracking2D, [100.0, 0.0]);
        g.connect(source, tracker, 0).unwrap();
        let mut r = Renderer::new();
        r.analyze_tracker(&mut g, tracker, 1, 3, &fmt).unwrap();
        let before: Vec<Vec<[f32; 2]>> = g
            .node(tracker)
            .unwrap()
            .param("points")
            .unwrap()
            .keys
            .iter()
            .map(|k| points_from_value(k.value.clone()).into_iter().map(|p| p.pos).collect())
            .collect();

        assert!(apply_track_confidence(&mut g, tracker, &[1, 2, 3], &[0.25]));

        let keys = &g.node(tracker).unwrap().param("points").unwrap().keys;
        for (i, key) in keys.iter().enumerate() {
            let points = points_from_value(key.value.clone());
            assert_eq!(points[0].track_confidence, 0.25);
            let after: Vec<[f32; 2]> = points.into_iter().map(|p| p.pos).collect();
            assert_eq!(after, before[i], "confidence rewrite must preserve geometry");
        }
    }

    #[test]
    fn analysis_keys_the_whole_pan_and_the_output_modes_follow_it() {
        // End-to-end version of the FHD case that used to lose the feature:
        // a fast vertical pan, tracked by the real analysis loop, then read
        // back through both output modes.
        let fmt = Format {
            width: 960,
            height: 540,
            fps: 24.0,
            start: 1,
            end: 12,
        };
        let pan = 20.0f32; // pixels per frame, downward
        let mut g = Graph::new();
        let noise = g.add_node(NodeKind::Noise, [0.0, 0.0]);
        let mv = g.add_node(NodeKind::Transform, [0.0, 100.0]);
        g.connect(noise, mv, 0).unwrap();
        {
            let node = g.node_mut(mv).unwrap();
            node.param_mut("wrap").unwrap().value = Value::Bool(true);
            let p = node.param_mut("y").unwrap();
            for f in 1..=12 {
                p.set_key(f as f32, Value::Float(pan * (f - 1) as f32), Interp::Linear);
            }
        }
        let tracker = g.add_node(NodeKind::Tracking2D, [200.0, 0.0]);
        {
            let node = g.node_mut(tracker).unwrap();
            node.set_points(
                "points",
                vec![MaskPoint::new([480.0 / 959.0, 270.0 / 539.0], 0.0)],
            );
            node.param_mut("pattern").unwrap().value = Value::Vec2([31.0, 31.0]);
            node.param_mut("search").unwrap().value = Value::Vec2([121.0, 121.0]);
            node.set_f("min_score", 0.5);
            node.param_mut("mode").unwrap().value =
                Value::Enum(crate::engine::tracking::motion::NONE);
        }
        g.connect(mv, tracker, 0).unwrap();

        let mut r = Renderer::new();
        let frames = r.analyze_tracker(&mut g, tracker, 1, 12, &fmt).unwrap();
        assert_eq!(frames, 11);
        let keys = g.node(tracker).unwrap().param("points").unwrap().keys.clone();
        assert_eq!(keys.len(), 12);
        for key in &keys {
            let Value::Points(pts) = &key.value else {
                panic!("expected points at frame {}", key.frame);
            };
            let y = pts[0].pos[1] * 539.0;
            let want = 270.0 + pan * (key.frame - 1.0);
            assert!(
                (y - want).abs() < 1.0,
                "frame {} tracked {:.2}px, expected {:.2}px",
                key.frame,
                y,
                want
            );
        }

        let patch_ssd = |a: &Image, ax: usize, ay: usize, b: &Image, bx: usize, by: usize| {
            let mut sum = 0.0f64;
            for dy in 0..21usize {
                for dx in 0..21usize {
                    let pa = a.pixel_at(ax + dx, ay + dy);
                    let pb = b.pixel_at(bx + dx, by + dy);
                    for c in 0..3 {
                        let d = (pa[c] - pb[c]) as f64;
                        sum += d * d;
                    }
                }
            }
            sum
        };

        let source1 = r.render(&g, mv, 1, &fmt).unwrap();
        // Steady: the feature that was at y = 270 in the reference frame is
        // back at y = 270, so the centre patch matches the reference.
        g.node_mut(tracker).unwrap().param_mut("mode").unwrap().value =
            Value::Enum(crate::engine::tracking::motion::STEADY);
        r.clear();
        let steady = r.render(&g, tracker, 12, &fmt).unwrap();
        let steady_ssd = patch_ssd(&steady, 470, 260, &source1, 470, 260);
        assert!(steady_ssd < 6.0, "steady frame 12 is not held: {}", steady_ssd);

        // Path: the frame is pushed along with the track, so the reference
        // patch now sits 220 px lower.
        g.node_mut(tracker).unwrap().param_mut("mode").unwrap().value =
            Value::Enum(crate::engine::tracking::motion::PATH);
        r.clear();
        let path = r.render(&g, tracker, 12, &fmt).unwrap();
        let path_ssd = patch_ssd(&path, 470, 480, &source1, 470, 40);
        assert!(path_ssd < 6.0, "path frame 12 did not move: {}", path_ssd);

        // The overlay map the viewer uses must be the inverse of Steady and
        // land the active point where the picture put it.
        let node = g.node(tracker).unwrap();
        let map = tracker_output_map(node, 12.0, [fmt.width as usize, fmt.height as usize])
            .expect("path output has a map");
        let moved = map.apply([480.0 / 959.0, 270.0 / 539.0]);
        assert!(
            (moved[1] * 539.0 - 490.0).abs() < 1.5,
            "overlay point mapped to {:.1}px",
            moved[1] * 539.0
        );
        let back = map.inverse().unwrap().apply(moved);
        assert!((back[1] - 270.0 / 539.0).abs() < 1e-4);
    }

    #[test]
    fn track_transform_keys_follow_and_invert_the_motion() {
        let mut node = Node::new(1, NodeKind::Tracking2D, "Track".into(), [0.0, 0.0]);
        node.param_mut("model").unwrap().value = Value::Enum(0);
        node.param_mut("reference").unwrap().value = Value::Int(1);
        let param = node.param_mut("points").unwrap();
        param.set_key(
            1.0,
            Value::Points(vec![MaskPoint::new([0.25, 0.5], 0.0)]),
            Interp::Linear,
        );
        param.set_key(
            2.0,
            Value::Points(vec![MaskPoint::new([0.35, 0.7], 0.0)]),
            Interp::Linear,
        );
        param.set_key(
            3.0,
            Value::Points(vec![MaskPoint::new([0.35, 0.7], 0.0)]),
            Interp::Linear,
        );
        let fmt = Format {
            width: 100,
            height: 100,
            fps: 24.0,
            start: 1,
            end: 3,
        };

        let forward = track_transform(&node, &fmt, TrackExportKind::MatchMove).unwrap();
        assert_eq!(forward.keys.len(), 3);
        assert!((forward.pivot[0] - 0.25).abs() < 1e-6);
        assert!((forward.pivot[1] - 0.5).abs() < 1e-6);
        let key = forward.keys[1];
        assert_eq!(key.frame, 2);
        // Coordinates use (width-1), so 0.1 of a 100 px frame is 9.9 px.
        assert!((key.x - 9.9).abs() < 1e-4, "x = {}", key.x);
        assert!((key.y - 19.8).abs() < 1e-4, "y = {}", key.y);
        assert!(key.angle.abs() < 1e-4);
        assert!((key.scale_x - 1.0).abs() < 1e-4);

        let inverse = track_transform(&node, &fmt, TrackExportKind::Stabilize).unwrap();
        let key = inverse.keys[1];
        assert!((key.x + 9.9).abs() < 1e-4, "x = {}", key.x);
        assert!((key.y + 19.8).abs() < 1e-4, "y = {}", key.y);
    }

    #[test]
    fn applied_track_transform_drives_transform_channels() {
        let mut node = Node::new(1, NodeKind::Tracking2D, "Track".into(), [0.0, 0.0]);
        node.param_mut("model").unwrap().value = Value::Enum(0);
        node.param_mut("reference").unwrap().value = Value::Int(1);
        let param = node.param_mut("points").unwrap();
        param.set_key(
            1.0,
            Value::Points(vec![MaskPoint::new([0.25, 0.5], 0.0)]),
            Interp::Linear,
        );
        param.set_key(
            2.0,
            Value::Points(vec![MaskPoint::new([0.35, 0.7], 0.0)]),
            Interp::Linear,
        );
        let fmt = Format {
            width: 100,
            height: 100,
            fps: 24.0,
            start: 1,
            end: 2,
        };
        let transform = track_transform(&node, &fmt, TrackExportKind::MatchMove).unwrap();

        let mut mover = Node::new(2, NodeKind::Transform, "Matchmover".into(), [0.0, 0.0]);
        apply_track_transform(&mut mover, &transform);
        let x = mover.param("x").unwrap();
        assert_eq!(x.keys.len(), 2);
        assert_eq!(x.keys[0].interp, Interp::Linear);
        assert!((x.value_at(2.0).as_f32() - 9.9).abs() < 1e-4);
        assert!((mover.f("center_x") - 0.25).abs() < 1e-6);
        assert!((mover.f("center_y") - 0.5).abs() < 1e-6);
        assert!((mover.param("scale_x").unwrap().value_at(2.0).as_f32() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn two_tracker_points_export_the_inverse_rotation_for_stabilizing() {
        let mut node = Node::new(1, NodeKind::Tracking2D, "Track".into(), [0.0, 0.0]);
        node.param_mut("reference").unwrap().value = Value::Int(1);
        // Two points are the minimum for a rotation solve. Rotate them 20°
        // around their midpoint between the reference and the tracked frame.
        let rotated = |p: [f32; 2]| {
            let a = 20.0_f32.to_radians();
            let dx = (p[0] - 0.5) * 99.0;
            let dy = (p[1] - 0.5) * 99.0;
            MaskPoint::new(
                [
                    0.5 + (dx * a.cos() - dy * a.sin()) / 99.0,
                    0.5 + (dx * a.sin() + dy * a.cos()) / 99.0,
                ],
                0.0,
            )
        };
        let reference = vec![
            MaskPoint::new([0.4, 0.5], 0.0),
            MaskPoint::new([0.6, 0.5], 0.0),
        ];
        let current = vec![rotated([0.4, 0.5]), rotated([0.6, 0.5])];
        let param = node.param_mut("points").unwrap();
        param.set_key(1.0, Value::Points(reference), Interp::Linear);
        param.set_key(2.0, Value::Points(current), Interp::Linear);
        let fmt = Format {
            width: 100,
            height: 100,
            fps: 24.0,
            start: 1,
            end: 2,
        };

        assert_eq!(tracker_point_count(&node, 1.0), 2);
        let forward = track_transform(&node, &fmt, TrackExportKind::MatchMove).unwrap();
        assert!(
            (forward.keys[1].angle - 20.0).abs() < 0.5,
            "matchmove angle = {}",
            forward.keys[1].angle
        );
        let stable = track_transform(&node, &fmt, TrackExportKind::Stabilize).unwrap();
        assert!(
            (stable.keys[1].angle + 20.0).abs() < 0.5,
            "stabilizer angle = {}",
            stable.keys[1].angle
        );
    }

    #[test]
    fn planar_transform_keys_include_scale_and_rotation() {
        let mut node = Node::new(1, NodeKind::PlanarTracker, "Plane".into(), [0.0, 0.0]);
        let corners = |scale: f32, angle: f32| {
            let c = angle.to_radians().cos() * scale * 0.3;
            let s = angle.to_radians().sin() * scale * 0.3;
            Value::Points(vec![
                MaskPoint::new([0.5 - c - s, 0.5 - s + c], 0.0),
                MaskPoint::new([0.5 + c - s, 0.5 + s + c], 0.0),
                MaskPoint::new([0.5 + c + s, 0.5 + s - c], 0.0),
                MaskPoint::new([0.5 - c + s, 0.5 - s - c], 0.0),
            ])
        };
        let param = node.param_mut("points").unwrap();
        param.set_key(1.0, corners(1.0, 0.0), Interp::Linear);
        param.set_key(2.0, corners(1.5, 20.0), Interp::Linear);
        let fmt = Format {
            width: 100,
            height: 100,
            fps: 24.0,
            start: 1,
            end: 2,
        };
        let transform = track_transform(&node, &fmt, TrackExportKind::MatchMove).unwrap();
        let key = transform.keys[1];
        assert!(
            (key.scale_x - 1.5).abs() < 1e-3,
            "scale = {}",
            key.scale_x
        );
        assert!(
            (key.angle - 20.0).abs() < 0.2,
            "angle = {}",
            key.angle
        );
        assert!(key.x.abs() < 1e-3 && key.y.abs() < 1e-3);
        assert!((transform.pivot[0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn tracker_follows_a_moving_pattern_through_a_movie() {
        use crate::engine::output::{MovieWriter, OutputFormat};
        if crate::engine::output::ffmpeg_exe().is_err() {
            eprintln!("FFmpeg not available; skipping movie tracker test");
            return;
        }
        let width = 64usize;
        let height = 36usize;
        let frames = 8usize;
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("noda_tracker_pattern.mp4");
        let path_str = path.to_string_lossy().to_string();
        let mut writer =
            MovieWriter::new(&path_str, OutputFormat::H264, width, height, 24.0).unwrap();
        for frame in 0..frames {
            let mut img = Image::new(width, height);
            for y in 0..height {
                for x in 0..width {
                    let background = 0.08 + 0.5 * x as f32 / width as f32;
                    img.px[y * width + x] = [background * 0.7, background, background * 0.5, 1.0];
                }
            }
            let cx = 16isize + frame as isize * 6;
            let cy = 18isize;
            for dy in -12isize..=12 {
                for dx in -12isize..=12 {
                    let x = (cx + dx) as usize;
                    let y = (cy + dy) as usize;
                    if x >= width || y >= height {
                        continue;
                    }
                    let core = dx.abs() <= 5 && dy.abs() <= 5;
                    img.px[y * width + x] = if core {
                        [1.0, 1.0, 0.15, 1.0]
                    } else {
                        [0.95, 0.05, 0.05, 1.0]
                    };
                }
            }
            writer.write_frame(&img, 0.0, 1.0).unwrap();
        }
        writer.finish().unwrap();

        let fmt = Format {
            width: width as u32,
            height: height as u32,
            fps: 24.0,
            start: 1,
            end: frames as i32,
        };
        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file).unwrap().set_text("path", &path_str);
        let tracker = g.add_node(NodeKind::Tracking2D, [100.0, 0.0]);
        g.node_mut(tracker).unwrap().set_points(
            "points",
            vec![MaskPoint::new(
                [16.0 / (width - 1) as f32, 18.0 / (height - 1) as f32],
                0.0,
            )],
        );
        {
            let node = g.node_mut(tracker).unwrap();
            node.param_mut("pattern").unwrap().value = crate::model::Value::Vec2([25.0, 25.0]);
            node.param_mut("search").unwrap().value = crate::model::Value::Vec2([121.0, 121.0]);
            node.set_f("min_score", 0.35);
        }
        g.connect(file, tracker, 0).unwrap();

        let mut r = Renderer::new();
        let analysed = r.analyze_tracker(&mut g, tracker, 1, frames as i32, &fmt).unwrap();
        assert_eq!(analysed, frames - 1);
        let final_pos = g
            .node(tracker)
            .unwrap()
            .param("points")
            .unwrap()
            .value_at(frames as f32);
        let pos = match final_pos {
            crate::model::Value::Points(points) => points[0].pos,
            other => panic!("expected points, got {:?}", other),
        };
        let expected = (16.0 + (frames - 1) as f32 * 6.0) / (width - 1) as f32;
        assert!(
            (pos[0] - expected).abs() < 0.05,
            "tracked x = {:.4}, expected {:.4}",
            pos[0],
            expected
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn tracker_progress_streams_keyed_points() {
        let fmt = Format {
            width: 64,
            height: 64,
            fps: 24.0,
            start: 1,
            end: 3,
        };
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        let tracker = g.add_node(NodeKind::Tracking2D, [100.0, 0.0]);
        g.connect(source, tracker, 0).unwrap();
        let mut r = Renderer::new();
        let mut events = Vec::new();
        let frames = r
            .analyze_tracker_inner(
                &mut g,
                tracker,
                1,
                3,
                &fmt,
                None,
                |done, total, frame, points| {
                    events.push((done, total, frame, points.to_vec()));
                },
            )
            .unwrap();
        assert_eq!(frames, 2);
        assert_eq!(events.len(), 3, "initial key plus one per analysed frame");
        assert_eq!(events[0].0, 0);
        assert_eq!(events[0].2, 1);
        assert_eq!(events[0].3, vec![[0.5, 0.5]]);
        assert_eq!(events[2].0, 2);
        assert_eq!(events[2].2, 3);
        assert_eq!(events[2].3.len(), 1);
    }

    #[test]
    fn tracker_analysis_can_be_cancelled_between_frames() {
        use std::sync::atomic::AtomicBool;
        let fmt = Format {
            width: 128,
            height: 128,
            fps: 24.0,
            start: 1,
            end: 8,
        };
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        let tracker = g.add_node(NodeKind::Tracking2D, [100.0, 0.0]);
        g.connect(source, tracker, 0).unwrap();
        let cancel = AtomicBool::new(true);
        let mut progress_calls = 0usize;
        let mut r = Renderer::new();
        let frames = r
            .analyze_tracker_inner(
                &mut g,
                tracker,
                1,
                8,
                &fmt,
                Some(&cancel),
                |_, _, _, _| progress_calls += 1,
            )
            .unwrap();
        assert_eq!(frames, 0);
        // The initial seed key is still reported so the UI can show a marker
        // at the start frame even when cancellation happens immediately.
        assert_eq!(progress_calls, 1);
    }

    #[test]
    fn planar_tracker_writes_one_key_per_analysed_frame() {
        let fmt = Format {
            width: 64,
            height: 64,
            fps: 24.0,
            start: 1,
            end: 3,
        };
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        let tracker = g.add_node(NodeKind::PlanarTracker, [100.0, 0.0]);
        g.connect(source, tracker, 0).unwrap();
        let mut r = Renderer::new();

        let frames = r.analyze_tracker(&mut g, tracker, 1, 3, &fmt).unwrap();
        assert_eq!(frames, 2);
        let keys = &g.node(tracker).unwrap().param("points").unwrap().keys;
        assert_eq!(keys.len(), 3);
        assert_eq!(keys[0].frame, 1.0);
        assert_eq!(keys[2].frame, 3.0);
        assert_eq!(keys[0].interp, Interp::Linear);
    }

    #[test]
    fn animated_parameter_changes_rendered_image_per_frame() {
        use crate::model::{Interp, Keyframe, Value};
        let fmt = tiny_format();
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let node = g.node_mut(id).unwrap();
        let param = node.param_mut("color").unwrap();
        param.keys = vec![
            Keyframe { frame: 1.0, value: Value::Color([0.0, 0.0, 0.0, 1.0]), interp: Interp::Linear, out_handle: None, in_handle: None },
            Keyframe { frame: 11.0, value: Value::Color([1.0, 1.0, 1.0, 1.0]), interp: Interp::Linear, out_handle: None, in_handle: None },
        ];
        let mut r = Renderer::new();
        let a = r.render(&g, id, 1, &fmt).unwrap();
        let b = r.render(&g, id, 6, &fmt).unwrap();
        let c = r.render(&g, id, 11, &fmt).unwrap();
        assert!(a.pixel_at(0, 0)[0] < 0.01, "frame 1 should be black");
        assert!(b.pixel_at(0, 0)[0] > 0.4 && b.pixel_at(0, 0)[0] < 0.6, "midpoint grey");
        assert!(c.pixel_at(0, 0)[0] > 0.99, "frame 11 should be white");
    }

    #[test]
    fn frame_hold_renders_the_source_at_the_held_frame() {
        use crate::model::{Interp, Keyframe, Value};
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("color").unwrap().keys = vec![
            Keyframe { frame: 1.0, value: Value::Color([0.0, 0.0, 0.0, 1.0]), interp: Interp::Linear, out_handle: None, in_handle: None },
            Keyframe { frame: 11.0, value: Value::Color([1.0, 0.0, 0.0, 1.0]), interp: Interp::Linear, out_handle: None, in_handle: None },
        ];
        let hold = g.add_node(NodeKind::FrameHold, [100.0, 0.0]);
        g.connect(source, hold, 0).unwrap();
        g.node_mut(hold).unwrap().param_mut("frame").unwrap().value = Value::Int(3);

        let mut r = Renderer::new();
        let at_3 = r.render(&g, hold, 3, &fmt).unwrap();
        let at_7 = r.render(&g, hold, 7, &fmt).unwrap();
        let source_at_3 = Renderer::new().render(&g, source, 3, &fmt).unwrap();
        assert_eq!(at_3.pixel_at(0, 0), source_at_3.pixel_at(0, 0));
        assert_eq!(at_7.pixel_at(0, 0), at_3.pixel_at(0, 0));
    }

    #[test]
    fn reformat_uses_node_dimensions_for_every_format_mode() {
        use crate::model::Value;
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let reformat = g.add_node(NodeKind::Reformat, [100.0, 0.0]);
        g.connect(source, reformat, 0).unwrap();
        g.node_mut(reformat).unwrap().param_mut("width").unwrap().value = Value::Int(7);
        g.node_mut(reformat).unwrap().param_mut("height").unwrap().value = Value::Int(3);

        // The default type must already honour the node format, otherwise
        // editing Width/Height appears to do nothing.
        let default = Renderer::new().render(&g, reformat, 1, &fmt).unwrap();
        assert_eq!((default.w, default.h), (7, 3));

        for mode in [0, 1, 6] {
            g.node_mut(reformat).unwrap().param_mut("mode").unwrap().value = Value::Int(mode);
            let out = Renderer::new().render(&g, reformat, 1, &fmt).unwrap();
            assert_eq!((out.w, out.h), (7, 3), "mode {mode} ignored Width/Height");
        }

        // Fit keeps the source aspect but Force This Shape pads/crops to the
        // exact node format.
        g.node_mut(reformat).unwrap().param_mut("mode").unwrap().value = Value::Int(4);
        g.node_mut(reformat).unwrap().param_mut("force").unwrap().value = Value::Bool(true);
        let fitted = Renderer::new().render(&g, reformat, 1, &fmt).unwrap();
        assert_eq!((fitted.w, fitted.h), (7, 3));
    }

    #[test]
    fn reformat_has_no_scale_mode() {
        let mut g = Graph::new();
        let reformat = g.add_node(NodeKind::Reformat, [100.0, 0.0]);
        let node = g.node(reformat).unwrap();
        assert!(node.param("scale_x").is_none());
        assert!(node.param("scale_y").is_none());
        let mode = node.param("mode").unwrap();
        assert_eq!(mode.options.get(2).map(String::as_str), Some("Width"));
        assert!(!mode.options.iter().any(|o| o == "Scale"));
    }

    #[test]
    fn new_colour_and_uv_nodes_dispatch_through_the_renderer() {
        use crate::model::Value;
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.8, 0.2, 0.2, 1.0]);

        let suppress = g.add_node(NodeKind::ColorSuppress, [100.0, 0.0]);
        g.connect(source, suppress, 0).unwrap();
        g.node_mut(suppress).unwrap().set_f("red_suppress", 1.0);
        let suppressed = Renderer::new().render(&g, suppress, 1, &fmt).unwrap();
        let p = suppressed.pixel_at(0, 0);
        assert!(
            (p[0] - 0.2).abs() < 1.0e-6 && (p[1] - 0.2).abs() < 1.0e-6 && (p[2] - 0.2).abs() < 1.0e-6,
            "unexpected suppression: {:?}",
            p
        );

        let uv = g.add_node(NodeKind::Background, [0.0, 200.0]);
        g.node_mut(uv).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.0, 0.0, 0.0, 1.0]);
        let distort = g.add_node(NodeKind::IDistort, [200.0, 0.0]);
        g.connect(source, distort, 0).unwrap();
        g.connect(uv, distort, 1).unwrap();
        let direct = Renderer::new().render(&g, source, 1, &fmt).unwrap();
        let warped = Renderer::new().render(&g, distort, 1, &fmt).unwrap();
        assert_eq!(warped.pixel_at(0, 0), direct.pixel_at(0, 0));
    }

    #[test]
    fn lens_distorsion_dispatches_through_the_renderer() {
        use crate::model::Value;
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let lens = g.add_node(NodeKind::LensDistorsion, [100.0, 0.0]);
        g.connect(source, lens, 0).unwrap();
        g.node_mut(lens).unwrap().param_mut("output_mode").unwrap().value = Value::Enum(1);

        let map = Renderer::new().render(&g, lens, 1, &fmt).unwrap();
        let centre = map.pixel_at(2, 2);
        assert!((centre[0] - 2.0 / 3.0).abs() < 1e-4, "{:?}", centre);
        assert!((centre[1] - 1.0 / 3.0).abs() < 1e-4, "{:?}", centre);
        assert_eq!(centre[3], 1.0);

        let node = g.node_mut(lens).unwrap();
        node.param_mut("output_mode").unwrap().value = Value::Enum(0);
        node.set_f("k1", -0.5);
        let direct = Renderer::new().render(&g, source, 1, &fmt).unwrap();
        let warped = Renderer::new().render(&g, lens, 1, &fmt).unwrap();
        assert_ne!(warped.px, direct.px);
    }

    #[test]
    fn filmlook_dispatches_through_the_renderer() {
        use crate::model::Value;
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let look = g.add_node(NodeKind::FilmLook, [100.0, 0.0]);
        g.connect(source, look, 0).unwrap();

        let base = Renderer::new().render(&g, source, 1, &fmt).unwrap();
        let graded = Renderer::new().render(&g, look, 1, &fmt).unwrap();
        assert_ne!(graded.px, base.px, "default film controls should change pixels");

        g.node_mut(look).unwrap().param_mut("mix").unwrap().value = Value::Float(0.0);
        let bypass = Renderer::new().render(&g, look, 1, &fmt).unwrap();
        assert_eq!(bypass.px, base.px);
    }

    #[test]
    fn custools_dispatches_through_the_renderer() {
        use crate::model::custools::{self, CustoolDefinition};
        use crate::model::Value;
        let fmt = tiny_format();
        let mut inner = Graph::new();
        let add = inner.add_node(NodeKind::Add, [0.0, 0.0]);
        let definition =
            custools::build_from_graph(&inner, &[add], "Tint step", "").unwrap();
        let dir = std::env::temp_dir().join(format!("noda-custool-engine-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("TintStep.custools");
        definition.save(&path).unwrap();

        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let tool = g.add_node(NodeKind::Custools, [100.0, 0.0]);
        g.connect(source, tool, 0).unwrap();
        custools::apply_definition(
            g.node_mut(tool).unwrap(),
            &CustoolDefinition::load(&path).unwrap(),
            &path.to_string_lossy(),
        );
        let binding = definition
            .exposed
            .iter()
            .find(|b| b.param == "color")
            .unwrap()
            .key
            .clone();

        g.node_mut(tool).unwrap().param_mut(&binding).unwrap().value =
            Value::Color([1.0, 0.0, 0.0, 1.0]);
        let red = Renderer::new().render(&g, tool, 1, &fmt).unwrap();
        g.node_mut(tool).unwrap().param_mut(&binding).unwrap().value =
            Value::Color([0.0, 0.0, 1.0, 1.0]);
        let blue = Renderer::new().render(&g, tool, 1, &fmt).unwrap();
        assert_ne!(red.px, blue.px, "exposed controls must reach the inner graph");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn stmap_dispatches_through_the_renderer() {
        use crate::model::Value;
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let uv = g.add_node(NodeKind::Background, [0.0, 200.0]);
        g.node_mut(uv).unwrap().param_mut("color").unwrap().value =
            Value::Color([2.0 / 3.0, 2.0 / 3.0, 0.0, 1.0]);
        let stmap = g.add_node(NodeKind::STMap, [100.0, 0.0]);
        g.connect(uv, stmap, 0).unwrap();
        g.connect(source, stmap, 1).unwrap();
        g.node_mut(stmap)
            .unwrap()
            .param_mut("v_origin")
            .unwrap()
            .value = Value::Enum(1);

        let direct = Renderer::new().render(&g, source, 1, &fmt).unwrap();
        let mapped = Renderer::new().render(&g, stmap, 1, &fmt).unwrap();
        let expected = direct.pixel_at(2, 2);
        let actual = mapped.pixel_at(2, 2);
        for c in 0..4 {
            assert!(
                (actual[c] - expected[c]).abs() < 1e-5,
                "channel {}: {:?} != {:?}",
                c,
                actual,
                expected
            );
        }

        g.node_mut(uv).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.1, 0.1, 0.0, 1.0]);
        let moved = Renderer::new().render(&g, stmap, 1, &fmt).unwrap();
        assert_ne!(moved.pixel_at(2, 2), actual);
    }

    #[test]
    fn file_in_proxy_keeps_transform_aligned_with_full_render() {
        let mut path = std::env::temp_dir();
        path.push(format!("noda-filein-proxy-{}.png", std::process::id()));
        image::RgbaImage::from_raw(64, 32, Image::filled(64, 32, [1.0, 0.5, 0.0, 1.0]).to_rgba8(0.0, 1.0, 0))
            .unwrap()
            .save(&path)
            .unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file)
            .unwrap()
            .set_text("path", &path.to_string_lossy());
        let transform = g.add_node(NodeKind::Transform, [100.0, 0.0]);
        g.connect(file, transform, 0).unwrap();
        g.node_mut(transform).unwrap().set_f("x", 8.0);

        let full_fmt = Format {
            width: 64,
            height: 32,
            ..Format::default()
        };
        let proxy_fmt = Format {
            width: 32,
            height: 16,
            ..Format::default()
        };
        // One renderer models the live app: the full frame is already in the
        // FileIn cache when the interaction proxy starts. Cache hits must not
        // leak that full-resolution frame into a half-resolution render.
        let mut renderer = Renderer::new();
        let full = renderer.render(&g, transform, 1, &full_fmt).unwrap();
        renderer.set_preview_scale(0.5);
        renderer.clear();
        let proxy = renderer.render(&g, transform, 1, &proxy_fmt).unwrap();

        assert_eq!((full.w, full.h), (64, 32));
        assert_eq!((proxy.w, proxy.h), (32, 16));
        let first_filled = |img: &Image| {
            (0..img.w)
                .find(|&x| img.pixel_at(x, img.h / 2)[3] > 0.5)
                .unwrap()
        };
        // Eight authored pixels at full size are four proxy pixels. If FileIn
        // stayed full-resolution during the proxy render, this would be eight
        // and the subject would jump when the full frame arrived.
        assert_eq!(first_filled(&full), 8);
        assert_eq!(first_filled(&proxy), 4);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn interaction_decode_limit_bounds_stills_without_changing_full_render() {
        let mut path = std::env::temp_dir();
        path.push(format!("noda-filein-cap-{}.png", std::process::id()));
        image::RgbaImage::from_raw(
            64,
            32,
            Image::filled(64, 32, [1.0, 0.5, 0.0, 1.0])
                .to_rgba8(0.0, 1.0, 0),
        )
        .unwrap()
        .save(&path)
        .unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file)
            .unwrap()
            .set_text("path", &path.to_string_lossy());

        let proxy_fmt = Format {
            width: 16,
            height: 8,
            ..Format::default()
        };
        let mut renderer = Renderer::new();
        renderer.set_preview_scale(0.5);
        renderer.set_file_decode_limit(Some(16));
        let proxy = renderer.render(&g, file, 1, &proxy_fmt).unwrap();
        assert_eq!(
            renderer.source_size(&path.to_string_lossy()),
            Some((64, 32)),
            "the UI must still report the native frame size"
        );
        // A 64x32 source capped to 16 px on the long side decodes at 16x8.
        // The old path would have decoded 64x32 first and then returned 32x16.
        assert_eq!((proxy.w, proxy.h), (16, 8));

        renderer.set_preview_scale(1.0);
        renderer.clear();
        let full_fmt = Format {
            width: 64,
            height: 32,
            ..Format::default()
        };
        let full = renderer.render(&g, file, 1, &full_fmt).unwrap();
        assert_eq!((full.w, full.h), (64, 32), "export-scale decode stays native");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn capped_preview_keeps_its_size_on_cache_hits_and_after_full_render() {
        let mut path = std::env::temp_dir();
        path.push(format!("noda-filein-preview-size-{}.png", std::process::id()));
        image::RgbaImage::from_raw(
            64,
            32,
            Image::filled(64, 32, [1.0, 0.5, 0.0, 1.0])
                .to_rgba8(0.0, 1.0, 0),
        )
        .unwrap()
        .save(&path)
        .unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file)
            .unwrap()
            .set_text("path", &path.to_string_lossy());

        let proxy_fmt = Format {
            width: 32,
            height: 16,
            ..Format::default()
        };
        let full_fmt = Format {
            width: 64,
            height: 32,
            ..Format::default()
        };
        let mut renderer = Renderer::new();
        renderer.set_preview_scale(0.5);
        renderer.set_file_decode_limit(Some(16));

        let first = renderer.render(&g, file, 1, &proxy_fmt).unwrap();
        assert_eq!((first.w, first.h), (16, 8));
        // A cache hit on a capped preview must return the same interaction
        // size; shrinking it a second time made the viewer drop to half size
        // on the next drag tick until the delayed full rebuild.
        let hit = renderer.render(&g, file, 1, &proxy_fmt).unwrap();
        assert_eq!(
            (hit.w, hit.h),
            (16, 8),
            "capped preview cache hits must keep their size"
        );

        renderer.set_preview_scale(1.0);
        renderer.clear();
        let full = renderer.render(&g, file, 1, &full_fmt).unwrap();
        assert_eq!((full.w, full.h), (64, 32));

        renderer.set_preview_scale(0.5);
        renderer.clear();
        let after_full = renderer.render(&g, file, 1, &proxy_fmt).unwrap();
        assert_eq!(
            (after_full.w, after_full.h),
            (16, 8),
            "a preview after a full render keeps the interaction size"
        );
        let after_full_hit = renderer.render(&g, file, 1, &proxy_fmt).unwrap();
        assert_eq!((after_full_hit.w, after_full_hit.h), (16, 8));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn uncapped_preview_resizes_full_cache_entries_consistently() {
        let mut path = std::env::temp_dir();
        path.push(format!("noda-filein-uncapped-size-{}.png", std::process::id()));
        image::RgbaImage::from_raw(
            32,
            16,
            Image::filled(32, 16, [1.0, 0.5, 0.0, 1.0])
                .to_rgba8(0.0, 1.0, 0),
        )
        .unwrap()
        .save(&path)
        .unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file)
            .unwrap()
            .set_text("path", &path.to_string_lossy());

        let proxy_fmt = Format {
            width: 16,
            height: 8,
            ..Format::default()
        };
        let full_fmt = Format {
            width: 32,
            height: 16,
            ..Format::default()
        };
        let mut renderer = Renderer::new();
        renderer.set_preview_scale(1.0);
        renderer.set_file_decode_limit(Some(64));
        let full = renderer.render(&g, file, 1, &full_fmt).unwrap();
        assert_eq!((full.w, full.h), (32, 16));

        renderer.set_preview_scale(0.5);
        renderer.clear();
        let first = renderer.render(&g, file, 1, &proxy_fmt).unwrap();
        assert_eq!((first.w, first.h), (16, 8));
        let hit = renderer.render(&g, file, 1, &proxy_fmt).unwrap();
        assert_eq!((hit.w, hit.h), (16, 8));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn file_in_reads_a_generated_proxy_only_during_interaction() {
        let dir = std::env::temp_dir().join(format!("noda-proxy-read-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let source = dir.join("plate.png");
        let write = |path: &Path, w: u32, h: u32, rgb: [f32; 3]| {
            let mut px = Image::new(w as usize, h as usize);
            for p in &mut px.px {
                *p = [rgb[0], rgb[1], rgb[2], 1.0];
            }
            image::RgbaImage::from_raw(w, h, px.to_rgba8(0.0, 1.0, 0))
                .unwrap()
                .save(path)
                .unwrap();
        };
        write(&source, 64, 32, [1.0, 0.0, 0.0]);
        let proxy = file_proxy::proxy_path(&source, 2, &dir.to_string_lossy());
        write(&proxy, 32, 16, [0.0, 1.0, 0.0]);

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let node = g.node_mut(file).unwrap();
        node.set_text("path", &source.to_string_lossy());
        node.param_mut("proxy").unwrap().value = crate::model::Value::Bool(true);
        node.param_mut("proxy_scale").unwrap().value = crate::model::Value::Enum(1);
        node.set_text("proxy_folder", &dir.to_string_lossy());

        let mut renderer = Renderer::new();
        renderer.set_preview_scale(0.5);
        renderer.set_file_decode_limit(Some(16));
        let fmt = Format { width: 16, height: 8, ..Format::default() };
        let preview = renderer.render(&g, file, 1, &fmt).unwrap();
        assert_eq!((preview.w, preview.h), (16, 8));
        assert!(
            preview.pixel_at(8, 4)[1] > 0.9 && preview.pixel_at(8, 4)[0] < 0.1,
            "interaction must read the green proxy, not the red source"
        );
        assert_eq!(renderer.source_size(&source.to_string_lossy()), Some((64, 32)));

        renderer.set_preview_scale(1.0);
        renderer.clear();
        let full_fmt = Format { width: 64, height: 32, ..Format::default() };
        let full = renderer.render(&g, file, 1, &full_fmt).unwrap();
        assert!(
            full.pixel_at(32, 16)[0] > 0.9 && full.pixel_at(32, 16)[1] < 0.1,
            "full renders must ignore proxies and read the original"
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_file_cache_keeps_the_newest_frame() {
        let mut path = std::env::temp_dir();
        path.push(format!("noda-filein-pin-{}.png", std::process::id()));
        let write = |rgb: [f32; 3]| {
            let mut px = Image::new(64, 32);
            for p in &mut px.px {
                *p = [rgb[0], rgb[1], rgb[2], 1.0];
            }
            image::RgbaImage::from_raw(64, 32, px.to_rgba8(0.0, 1.0, 0))
                .unwrap()
                .save(&path)
                .unwrap();
        };
        write([1.0, 0.0, 0.0]);

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file)
            .unwrap()
            .set_text("path", &path.to_string_lossy());
        let fmt = Format {
            width: 64,
            height: 32,
            ..Format::default()
        };
        // 64x32 f32 is 32 KB, deliberately larger than each cache budget.
        let mut renderer = Renderer::with_limits(1024, 1024);
        let first = renderer.render(&g, file, 1, &fmt).unwrap();
        write([0.0, 1.0, 0.0]);
        renderer.clear();
        let second = renderer.render(&g, file, 1, &fmt).unwrap();
        assert_eq!(
            second.pixel_at(0, 0),
            first.pixel_at(0, 0),
            "the oversized frame must stay in the file cache"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn preview_scale_keeps_pixel_sized_text_visually_consistent() {
        let mut g = Graph::new();
        let text = g.add_node(NodeKind::Text, [0.0, 0.0]);
        {
            let n = g.node_mut(text).unwrap();
            n.param_mut("text").unwrap().value = Value::Text("AB".into());
            n.param_mut("size").unwrap().value = Value::Float(24.0);
            n.param_mut("position").unwrap().value = Value::Vec2([0.1, 0.75]);
        }

        let bounds = |img: &Image| -> (f32, f32, f32, f32) {
            let (mut x0, mut y0) = (img.w as f32, img.h as f32);
            let (mut x1, mut y1) = (0.0_f32, 0.0_f32);
            for y in 0..img.h {
                for x in 0..img.w {
                    if img.pixel_at(x, y)[3] > 0.1 {
                        x0 = x0.min(x as f32);
                        y0 = y0.min(y as f32);
                        x1 = x1.max(x as f32);
                        y1 = y1.max(y as f32);
                    }
                }
            }
            (x0 / img.w as f32, x1 / img.w as f32, y0 / img.h as f32, y1 / img.h as f32)
        };

        let full_fmt = Format { width: 128, height: 64, ..Format::default() };
        let proxy_fmt = Format { width: 64, height: 32, ..Format::default() };
        let mut renderer = Renderer::new();
        let full = renderer.render(&g, text, 1, &full_fmt).unwrap();
        renderer.set_preview_scale(0.5);
        let proxy = renderer.render(&g, text, 1, &proxy_fmt).unwrap();
        let (fx0, fx1, fy0, fy1) = bounds(&full);
        let (px0, px1, py0, py1) = bounds(&proxy);
        assert!(
            (fx0 - px0).abs() < 0.06
                && (fx1 - px1).abs() < 0.06
                && (fy0 - py0).abs() < 0.06
                && (fy1 - py1).abs() < 0.06,
            "preview text changed size or position: full {:?}, proxy {:?}",
            (fx0, fx1, fy0, fy1),
            (px0, px1, py0, py1)
        );
    }

    #[test]
    fn noise_is_static_but_its_parameters_can_be_keyed() {
        let fmt = Format { width: 32, height: 32, ..Format::default() };
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Noise, [0.0, 0.0]);
        let scale = g.node_mut(id).unwrap().param_mut("scale").unwrap();
        scale.set_key(1.0, Value::Float(4.0), Interp::Linear);
        scale.set_key(2.0, Value::Float(16.0), Interp::Linear);

        let first = Renderer::new().render(&g, id, 1, &fmt).unwrap();
        let same_frame = Renderer::new().render(&g, id, 1, &fmt).unwrap();
        let next_frame = Renderer::new().render(&g, id, 2, &fmt).unwrap();
        assert_eq!(first.px, same_frame.px);
        assert_ne!(first.px, next_frame.px, "keyed Scale must still animate Noise");
    }

    #[test]
    fn retime_warp_value_interpolates_the_curve() {
        let identity = crate::model::node::retime_identity_warp();
        assert!((retime_warp_value(&identity, 0.25) - 0.25).abs() < 1e-6);
        let points = vec![
            MaskPoint::new([0.0, 0.0], 0.0),
            MaskPoint::new([0.5, 1.0], 0.0),
            MaskPoint::new([1.0, 0.0], 0.0),
        ];
        assert!((retime_warp_value(&points, 0.25) - 0.5).abs() < 1e-6);
        assert!((retime_warp_value(&points, 0.75) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn retime_bezier_handles_change_the_curve_but_legacy_points_stay_linear() {
        let mut first = MaskPoint::new([0.0, 0.0], 0.0);
        first.out_handle = [0.2, 0.4];
        let mut last = MaskPoint::new([1.0, 0.0], 0.0);
        last.in_handle = [-0.2, 0.4];
        let bezier = vec![first, last];
        let legacy = vec![
            MaskPoint::new([0.0, 0.0], 0.0),
            MaskPoint::new([1.0, 0.0], 0.0),
        ];

        assert!(retime_point_is_bezier(&bezier[0]));
        assert!(!retime_point_is_bezier(&legacy[0]));
        assert!((retime_warp_value(&legacy, 0.5)).abs() < 1e-6);
        let lifted = retime_warp_value(&bezier, 0.5);
        assert!(lifted > 0.25, "bezier handle should lift the midpoint: {lifted}");

        let samples = retime_warp_samples(&bezier, 8);
        assert_eq!(samples.first().copied(), Some([0.0, 0.0]));
        assert_eq!(samples.last().copied(), Some([1.0, 0.0]));
        assert!(samples.iter().any(|p| p[1] > 0.25));
    }

    #[test]
    fn contact_sheet_dispatches_through_the_renderer() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let red = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let green = g.add_node(NodeKind::Background, [0.0, 100.0]);
        g.node_mut(red).unwrap().param_mut("color").unwrap().value =
            Value::Color([1.0, 0.0, 0.0, 1.0]);
        g.node_mut(green).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.0, 1.0, 0.0, 1.0]);
        let sheet = g.add_node(NodeKind::ContactSheet, [200.0, 0.0]);
        g.connect(red, sheet, 0).unwrap();
        g.connect(green, sheet, 1).unwrap();
        {
            let node = g.node_mut(sheet).unwrap();
            node.param_mut("resolution").unwrap().value = Value::Vec2([8.0, 4.0]);
            node.param_mut("rows_columns").unwrap().value = Value::Vec2([2.0, 1.0]);
        }
        let out = Renderer::new().render(&g, sheet, 1, &fmt).unwrap();
        assert_eq!(out.pixel_at(0, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(out.pixel_at(4, 0), [0.0, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn contact_sheet_tile_plan_matches_the_render_path() {
        let mut g = Graph::new();
        let clip = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let grad = g.add_node(NodeKind::ColorWheel, [0.0, 0.0]);
        let sheet = g.add_node(NodeKind::ContactSheet, [100.0, 0.0]);
        g.connect(clip, sheet, 0).unwrap();
        g.connect(grad, sheet, 1).unwrap();
        {
            let node = g.node_mut(sheet).unwrap();
            // 2 frames relative to the current one, both inputs.
            node.param_mut("frame_range").unwrap().value = Value::Vec2([0.0, 1.0]);
            node.param_mut("resolution").unwrap().value = Value::Vec2([8.0, 4.0]);
            node.param_mut("rows_columns").unwrap().value = Value::Vec2([2.0, 2.0]);
        }
        let n = crate::script::eval_node(g.node(sheet).unwrap(), &g, &Format::default(), 7.0);
        let plan = contact_sheet_tiles(&n, 7, &g);
        assert_eq!(plan.len(), 4);
        assert_eq!(plan[0], (clip, 7, "RGBA · 7".to_string()));
        assert_eq!(plan[1], (clip, 8, "RGBA · 8".to_string()));
        assert_eq!(plan[3], (grad, 8, "ColorWheel1 · 8".to_string()));

        // A partially built sheet still has the final dimensions, so the
        // viewer never rescales as the remaining tiles arrive.
        let red = Image::filled(2, 2, [1.0, 0.0, 0.0, 1.0]);
        let partial = contact_sheet_finish(&n, &[red], &[plan[0].2.clone()]);
        assert_eq!((partial.w, partial.h), (8, 4));
        assert_eq!(partial.pixel_at(0, 0), [1.0, 0.0, 0.0, 1.0]);

        // Absolute ranges ignore the playhead, and reversed bounds are sorted.
        {
            let node = g.node_mut(sheet).unwrap();
            node.param_mut("absolute").unwrap().value = Value::Bool(true);
            node.param_mut("frame_range").unwrap().value = Value::Vec2([9.0, 8.0]);
        }
        let n = crate::script::eval_node(g.node(sheet).unwrap(), &g, &Format::default(), 7.0);
        let plan = contact_sheet_tiles(&n, 7, &g);
        assert_eq!(plan.len(), 4);
        assert_eq!(plan[0].1, 8);
        assert_eq!(plan[1].1, 9);
    }

    #[test]
    fn contact_sheet_tiles_rendered_one_at_a_time_match_the_full_render() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let colours = [
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 0.0, 1.0],
        ];
        let sheet = g.add_node(NodeKind::ContactSheet, [100.0, 0.0]);
        for (i, colour) in colours.iter().enumerate() {
            let src = g.add_node(NodeKind::Background, [0.0, i as f32 * 40.0]);
            g.node_mut(src).unwrap().param_mut("color").unwrap().value =
                Value::Color(*colour);
            g.connect(src, sheet, i).unwrap();
        }
        {
            let node = g.node_mut(sheet).unwrap();
            node.param_mut("resolution").unwrap().value = Value::Vec2([8.0, 8.0]);
            node.param_mut("rows_columns").unwrap().value = Value::Vec2([2.0, 2.0]);
        }
        let full = Renderer::new().render(&g, sheet, 0, &fmt).unwrap();

        // This is the viewer's incremental loop: one tile per frame, each
        // rendered into the cache, with the same assembly call each time.
        let mut renderer = Renderer::new();
        let node = crate::script::eval_node(g.node(sheet).unwrap(), &g, &fmt, 0.0);
        let plan = contact_sheet_tiles(&node, 0, &g);
        let mut tiles = Vec::new();
        let mut labels = Vec::new();
        for (index, (id, frame, label)) in plan.into_iter().enumerate() {
            let img = renderer.render(&g, id, frame, &fmt).unwrap();
            tiles.push((*img).clone());
            labels.push(label);
            let partial = contact_sheet_finish(&node, &tiles, &labels);
            assert_eq!((partial.w, partial.h), (full.w, full.h));
            // Four tiles in a 2x2 grid on 8x8 with no gap: 4x4 cells, filled
            // from the top-left in input order.
            let cx = (index % 2) * 4;
            let cy = (index / 2) * 4;
            assert_eq!(
                partial.pixel_at(cx, cy),
                colours[index],
                "tile {index} did not land in cell ({cx}, {cy})"
            );
        }
        let assembled = contact_sheet_finish(&node, &tiles, &labels);
        for y in 0..full.h {
            for x in 0..full.w {
                assert_eq!(assembled.pixel_at(x, y), full.pixel_at(x, y));
            }
        }
    }

    #[test]
    fn retime_dispatches_through_the_renderer() {
        let mut fmt = tiny_format();
        fmt.start = 1;
        fmt.end = 10;
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Text, [0.0, 0.0]);
        g.node_mut(source).unwrap().param_mut("mode").unwrap().value = Value::Enum(2);
        let retime = g.add_node(NodeKind::Retime, [100.0, 0.0]);
        g.connect(source, retime, 0).unwrap();
        g.node_mut(retime).unwrap().param_mut("speed").unwrap().value = Value::Float(2.0);

        let expected = Renderer::new().render(&g, source, 3, &fmt).unwrap();
        let actual = Renderer::new().render(&g, retime, 2, &fmt).unwrap();
        assert_eq!(actual.px, expected.px);
    }

    #[test]
    fn edge_detect_dispatches_through_the_renderer() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let edge = g.add_node(NodeKind::EdgeDetect, [100.0, 0.0]);
        g.connect(source, edge, 0).unwrap();
        let direct = Renderer::new().render(&g, source, 1, &fmt).unwrap();
        let detected = Renderer::new().render(&g, edge, 1, &fmt).unwrap();
        assert_ne!(detected.px, direct.px);
    }

    #[test]
    fn normalize_dispatches_through_the_renderer() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let ramp = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let normalize = g.add_node(NodeKind::Normalize, [100.0, 0.0]);
        g.connect(ramp, normalize, 0).unwrap();
        let source = Renderer::new().render(&g, ramp, 1, &fmt).unwrap();
        let out = Renderer::new().render(&g, normalize, 1, &fmt).unwrap();
        assert_ne!(out.px, source.px);
        assert!(out.px[0][0] < 0.01, "first ramp sample should be 0");
        let last = out.px.last().unwrap();
        assert!(last[0] > 0.99, "last ramp sample should be 1");
        assert_eq!(last[3], 1.0, "source alpha is preserved");
    }

    #[test]
    fn precomp_renders_the_referenced_project_output() {
        let fmt = tiny_format();
        let mut sub = Project::default();
        sub.format = fmt.clone();
        sub.current_frame = 1;
        let source = sub.graph.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let viewer = sub.graph.add_node(NodeKind::Viewer, [100.0, 0.0]);
        sub.graph.connect(source, viewer, 0).unwrap();
        sub.viewer = Some(viewer);
        let mut path = std::env::temp_dir();
        path.push(format!("noda-precomp-{}.noda", std::process::id()));
        sub.save(&path).unwrap();

        let mut g = Graph::new();
        let pre = g.add_node(NodeKind::Precomp, [0.0, 0.0]);
        {
            let node = g.node_mut(pre).unwrap();
            node.param_mut("project").unwrap().value =
                Value::Text(path.to_string_lossy().into_owned());
            node.param_mut("pre_render").unwrap().value = Value::Bool(false);
        }
        let direct = Renderer::new().render(&sub.graph, viewer, 1, &fmt).unwrap();
        let through = Renderer::new().render(&g, pre, 1, &fmt).unwrap();
        assert_eq!(through.px, direct.px);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn depth_map_reports_a_missing_model_without_crashing() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::DepthMap, [0.0, 0.0]);
        {
            let node = g.node_mut(id).unwrap();
            node.param_mut("provider").unwrap().value =
                Value::Enum(depth_map::DEPTH_PROVIDER_ONNX);
            node.param_mut("model").unwrap().value =
                Value::Text("Z:/noda-no-such-depth.onnx".into());
            node.param_mut("runtime").unwrap().value =
                Value::Text("Z:/noda-no-such-ort.dll".into());
        }
        let mut renderer = Renderer::new();
        let img = renderer.render(&g, id, 0, &fmt).unwrap();
        assert_eq!(img.w, fmt.width as usize);
        assert_eq!(img.h, fmt.height as usize);
        assert!(
            renderer.log.iter().any(|line| line.contains("DepthMap")),
            "missing model should be reported"
        );
    }

    #[test]
    fn depth_map_defaults_to_a_procedural_plane_without_a_model() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let depth = g.add_node(NodeKind::DepthMap, [200.0, 0.0]);
        g.connect(source, depth, 0).unwrap();
        let mut renderer = Renderer::new();
        let img = renderer.render(&g, depth, 0, &fmt).unwrap();
        let plane = img
            .channels
            .get("Z")
            .expect("procedural depth must write the Z sidecar");
        let lo = plane.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = plane.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(hi - lo > 0.01, "depth plane must vary: {}..{}", lo, hi);
        assert!(
            !renderer.log.iter().any(|line| line.contains("DepthMap needs")),
            "procedural depth must not ask for a model or runtime"
        );
    }

    #[test]
    fn normal_map_of_a_blank_source_is_neutral() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::NormalMap, [0.0, 0.0]);
        let img = Renderer::new().render(&g, id, 0, &fmt).unwrap();
        assert_eq!(img.w, fmt.width as usize);
        assert_eq!(img.h, fmt.height as usize);
        for p in &img.px {
            assert!((p[0] - 0.5).abs() < 1.0e-5);
            assert!((p[1] - 0.5).abs() < 1.0e-5);
            assert!((p[2] - 1.0).abs() < 1.0e-5);
        }
    }

    #[test]
    fn relight2d_without_normal_or_depth_passes_is_a_passthrough() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let bg = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let relight = g.add_node(NodeKind::Relight2D, [200.0, 0.0]);
        g.connect(bg, relight, 0).unwrap();
        let mut renderer = Renderer::new();
        let expected = renderer.render(&g, bg, 0, &fmt).unwrap();
        let out = renderer.render(&g, relight, 0, &fmt).unwrap();
        assert_eq!(out.px, expected.px);
    }

    #[test]
    fn relight3d_resolves_the_camera_wired_into_its_camera_socket() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let camera = g.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        g.node_mut(camera).unwrap().set_f("translate_x", 4.0);
        let relight = g.add_node(NodeKind::Relight3D, [200.0, 0.0]);
        g.connect(camera, relight, 1).unwrap();
        let node = g.node(relight).unwrap();
        let (camera_model, warning) = relight3d_camera(&g, node, 0, &fmt);
        assert!(warning.is_none());
        assert!((camera_model.position().x - 4.0).abs() < 1e-5);
    }

    #[test]
    fn degrain_renderer_reads_clamped_neighbour_frames() {
        let mut fmt = tiny_format();
        fmt.start = 0;
        fmt.end = 2;
        let mut g = Graph::new();
        let bg = g.add_node(NodeKind::Background, [0.0, 0.0]);
        {
            let p = g.node_mut(bg).unwrap().param_mut("color").unwrap();
            p.set_key(0.0, Value::Color([0.5, 0.5, 0.5, 1.0]), Interp::Linear);
            p.set_key(1.0, Value::Color([0.0, 0.0, 0.0, 1.0]), Interp::Linear);
            p.set_key(2.0, Value::Color([0.5, 0.5, 0.5, 1.0]), Interp::Linear);
        }
        let degrain = g.add_node(NodeKind::Degrain, [200.0, 0.0]);
        {
            let node = g.node_mut(degrain).unwrap();
            node.param_mut("method").unwrap().value = Value::Enum(1);
            node.param_mut("temporal_amount").unwrap().value = Value::Float(1.0);
            node.param_mut("motion_threshold").unwrap().value = Value::Float(1.0);
            node.param_mut("spatial_amount").unwrap().value = Value::Float(0.0);
            // This regression is about neighbour clamping, not the new global
            // flicker compensation. Keep the legacy averaging behaviour here.
            node.param_mut("flicker_amount").unwrap().value = Value::Float(0.0);
        }
        g.connect(bg, degrain, 0).unwrap();
        let mut renderer = Renderer::new();
        let source = renderer.render(&g, bg, 1, &fmt).unwrap();
        let out = renderer.render(&g, degrain, 1, &fmt).unwrap();
        assert!((source.px[0][0] - 0.0).abs() < 1e-5);
        assert!((out.px[0][0] - 0.5).abs() < 1e-5, "{:?}", out.px[0]);
    }

    #[test]
    fn deform_node_routes_all_four_tabs_through_the_renderer() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let ramp = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let deform = g.add_node(NodeKind::Deform, [200.0, 0.0]);
        g.connect(ramp, deform, 0).unwrap();
        let mut renderer = Renderer::new();
        let source = renderer.render(&g, ramp, 0, &fmt).unwrap();

        for mode in 0..4 {
            {
                let node = g.node_mut(deform).unwrap();
                node.param_mut("deformer").unwrap().value = Value::Enum(mode);
                node.param_mut("mix").unwrap().value = Value::Float(1.0);
                node.param_mut("strength").unwrap().value = Value::Float(1.0);
            }
            renderer.invalidate_from(&g, deform);
            let out = renderer.render(&g, deform, 0, &fmt).unwrap();
            assert_eq!((out.w, out.h), (fmt.width as usize, fmt.height as usize));
            assert!(
                out.px.iter().all(|p| p.iter().all(|v| v.is_finite())),
                "mode {} produced non-finite pixels",
                mode
            );
            if mode >= 2 {
                assert_ne!(out.px, source.px, "mode {} did not deform the ramp", mode);
            }
        }
    }

    #[test]
    fn sidecar_channels_survive_a_partial_strength_blend() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::DepthMap, [0.0, 0.0]);
        g.node_mut(id).unwrap().param_mut("strength").unwrap().value = Value::Float(0.5);
        let mut result = Image::filled(fmt.width as usize, fmt.height as usize, [1.0; 4]);
        result
            .channels
            .insert("Z".into(), vec![0.2; result.w * result.h]);
        let result = Arc::new(result);
        let mut renderer = Renderer::new();
        let node = g.node(id).unwrap().clone();
        let out = renderer.apply_strength(&g, &node, &result, 0, &fmt);
        assert_eq!(out.channels.get("Z"), result.channels.get("Z"));
    }

    #[test]
    fn resized_images_keep_resampled_sidecar_channels() {
        let mut img = Image::filled(4, 4, [0.0; 4]);
        let values: Vec<f32> = (0..16).map(|v| v as f32).collect();
        img.channels
            .insert("View Layer.CryptoObject00.r".into(), values);

        let small = img.resized(2, 2);
        let plane = small
            .channels
            .get("View Layer.CryptoObject00.r")
            .expect("sidecar survives proxy resize");
        assert_eq!(plane.len(), 4);
        assert!((plane[0] - 2.5).abs() < 1e-5, "{:?}", plane);
        assert!((plane[3] - 12.5).abs() < 1e-5, "{:?}", plane);
    }

    /// Turning colour management on must not change an existing comp. The
    /// default settings and the legacy gamma path have to agree to within 8-bit
    /// rounding, or every project would shift the moment OCIO was introduced.
    #[test]
    fn ocio_display_encode_matches_the_gamma_path_by_default() {
        let mut img = Image::new(4, 1);
        img.px = vec![
            [0.18, 0.18, 0.18, 1.0],
            [0.5, 0.25, 0.75, 1.0],
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        ];
        let processor = ocio::ColourSettings::default()
            .display_processor()
            .unwrap()
            .unwrap();
        let legacy = img.to_rgba8(0.0, 1.0, 0);
        let managed = img.to_rgba8_display(0.0, 0, &DisplayEncode::Ocio(processor));
        assert_eq!(legacy.len(), managed.len());
        for (i, (a, b)) in legacy.iter().zip(managed.iter()).enumerate() {
            assert!(
                (*a as i32 - *b as i32).abs() <= 1,
                "byte {i}: legacy {a} managed {b}"
            );
        }
    }

    /// The ColorSpace node's OCIO mode has to resolve through the config, not
    /// through a hard-coded transfer function.
    #[test]
    fn colorspace_node_converts_through_the_config() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let src = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let cs = g.add_node(NodeKind::ColorSpace, [200.0, 0.0]);
        g.node_mut(src).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.18, 0.18, 0.18, 1.0]);
        {
            let n = g.node_mut(cs).unwrap();
            n.param_mut("mode").unwrap().value = Value::Enum(4);
            n.param_mut("source_space").unwrap().value =
                Value::Text("Linear Rec.709 (sRGB)".into());
            n.param_mut("dest_space").unwrap().value =
                Value::Text("sRGB Encoded Rec.709 (sRGB)".into());
        }
        g.connect(src, cs, 0).unwrap();

        let mut r = Renderer::new();
        r.set_colour_config(ocio::config_for(None).ok());
        let img = r.render(&g, cs, 1, &fmt).unwrap();
        let expected = linear_to_srgb(0.18);
        let got = img.pixel_at(0, 0)[0];
        assert!(
            (got - expected).abs() < 1e-4,
            "expected {expected}, got {got}"
        );
        assert_eq!(img.pixel_at(0, 0)[3], 1.0);
    }

    /// Without a config the node must pass its input through rather than fail
    /// the render: a comp has to stay openable when its config is missing.
    #[test]
    fn colorspace_node_without_a_config_passes_through() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let src = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let cs = g.add_node(NodeKind::ColorSpace, [200.0, 0.0]);
        g.node_mut(src).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.18, 0.18, 0.18, 1.0]);
        {
            let n = g.node_mut(cs).unwrap();
            n.param_mut("mode").unwrap().value = Value::Enum(4);
            n.param_mut("source_space").unwrap().value = Value::Text("ACEScg".into());
            n.param_mut("dest_space").unwrap().value =
                Value::Text("sRGB Encoded Rec.709 (sRGB)".into());
        }
        g.connect(src, cs, 0).unwrap();

        // No set_colour_config call: the renderer has nothing to resolve with.
        let img = Renderer::new().render(&g, cs, 1, &fmt).unwrap();
        assert!((img.pixel_at(0, 0)[0] - 0.18).abs() < 1e-5);
    }

    /// Manual diagnostic, not a gate: `cargo test --release perf_ocio_display
    /// -- --ignored --nocapture` reports what a full-HD display encode costs for
    /// each view. The ACES 2.0 chain is roughly ten times the sRGB curve, which
    /// is why colour-managed comps keep the GPU preview on the CPU display path.
    #[test]
    #[ignore]
    fn perf_ocio_display() {
        let mut img = Image::new(1920, 1080);
        for p in img.px.iter_mut() {
            *p = [0.18, 0.25, 0.05, 1.0];
        }
        for (label, view) in [
            ("legacy", None),
            ("un-tone-mapped", Some("Un-tone-mapped")),
            ("aces2-sdr", Some("ACES 2.0 - SDR 100 nits (Rec.709)")),
        ] {
            let enc = match view {
                None => DisplayEncode::Gamma(1.0),
                Some(v) => {
                    let mut s = ocio::ColourSettings::default();
                    s.scene_space = "ACEScg".into();
                    s.view = v.into();
                    DisplayEncode::Ocio(s.display_processor().unwrap().unwrap())
                }
            };
            let t = std::time::Instant::now();
            let _ = img.to_rgba8_display(0.0, 0, &enc);
            println!("{label}: {:?}", t.elapsed());
        }
    }

    /// Movie playback used to launch a fresh FFmpeg for every frame and
    /// rescan the clip from its first frame. Verify that a short run of
    /// consecutive frames shares one decoder and that a backwards scrub is
    /// answered from the decoded-frame cache.
    #[test]
    fn movie_file_in_reuses_one_decoder_across_playback_frames() {
        use crate::engine::output::{ffmpeg_exe, ffprobe_exe, MovieWriter, OutputFormat};
        if ffmpeg_exe().is_err() || ffprobe_exe().is_err() {
            eprintln!("FFmpeg not available; skipping movie playback cache test");
            return;
        }
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("noda_filein_cache.mp4");
        let mut writer =
            MovieWriter::new(path.to_str().unwrap(), OutputFormat::H264, 32, 18, 25.0).unwrap();
        for i in 0..6 {
            let v = 0.05 + i as f32 * 0.15;
            writer
                .write_frame(&Image::filled(32, 18, [v, v, v, 1.0]), 0.0, 1.0)
                .unwrap();
        }
        writer.finish().unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file)
            .unwrap()
            .set_text("path", &path.to_string_lossy());
        let fmt = Format {
            width: 32,
            height: 18,
            fps: 25.0,
            start: 0,
            end: 5,
        };
        let mut r = Renderer::new();
        for f in 0..3 {
            let img = r.render(&g, file, f, &fmt).unwrap();
            assert_eq!((img.w, img.h), (32, 18));
        }
        assert_eq!(r.files.len(), 3, "each played frame should be cached");
        let next = r.movie_stream.as_ref().map(|(_, s)| s.next_index());
        assert_eq!(next, Some(3), "playback should stay on one decoder");

        // Different dimensions bypass the composite cache but not the file
        // cache: a backwards scrub must not restart or advance the decoder.
        let alt = Format {
            width: 16,
            height: 9,
            ..fmt.clone()
        };
        r.render(&g, file, 1, &alt).unwrap();
        assert_eq!(r.movie_stream.as_ref().map(|(_, s)| s.next_index()), Some(3));

        r.clear_files();
        assert!(r.movie_stream.is_none());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn brightness_applies_after_an_upstream_node() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let bg = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let bright = g.add_node(NodeKind::Brightness, [0.0, 0.0]);
        g.node_mut(bright).unwrap().inputs[0] = Some(bg);
        let mut r = Renderer::new();
        let base = r.render(&g, bg, 0, &fmt).unwrap();
        let before = r.render(&g, bright, 0, &fmt).unwrap();
        assert_eq!(base.pixel_at(0, 0), before.pixel_at(0, 0));
        g.node_mut(bright).unwrap().param_mut("gain").unwrap().value = Value::Float(0.0);
        r.invalidate_from(&g, bright);
        let after = r.render(&g, bright, 0, &fmt).unwrap();
        assert_ne!(before.pixel_at(0, 0), after.pixel_at(0, 0));
    }

    #[test]
    fn transform_motion_blur_streaks_keyed_translation() {
        use crate::model::Interp;
        let fmt = tiny_format();
        let mut g = Graph::new();
        let plate = g.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        let transform = g.add_node(NodeKind::Transform, [100.0, 0.0]);
        g.node_mut(transform).unwrap().inputs[0] = Some(plate);
        let p = g.node_mut(transform).unwrap().param_mut("x").unwrap();
        p.set_key(1.0, Value::Float(0.0), Interp::Linear);
        p.set_key(3.0, Value::Float(12.0), Interp::Linear);

        let mut r = Renderer::new();
        let sharp = r.render(&g, transform, 2, &fmt).unwrap();
        let node = g.node_mut(transform).unwrap();
        node.param_mut("mb_enabled").unwrap().value = Value::Bool(true);
        node.param_mut("mb_shutter").unwrap().value = Value::Float(1.0);
        node.param_mut("mb_samples").unwrap().value = Value::Int(4);
        r.invalidate_from(&g, transform);
        let blurred = r.render(&g, transform, 2, &fmt).unwrap();
        assert_ne!(sharp.px, blurred.px, "shutter must smear the moving plate");
        assert!(blurred.px.iter().any(|p| p[3] > 0.0), "blur must keep pixels");
    }

    #[test]
    fn cached_image_for_size_reuses_a_differently_keyed_render() {
        let mut r = Renderer::new();
        let image = Arc::new(Image::filled(64, 32, [0.2, 0.4, 0.6, 1.0]));
        let key = (42, 7, 1, 1);
        r.cache.insert(key, image.clone());
        r.cache_order.push_back(key);
        r.cache_bytes += image_bytes(&image);

        let hit = r.cached_image_for_size(42, 7, 64, 32).expect("size cache hit");
        assert!(Arc::ptr_eq(&hit, &image));
        assert!(r.cached_image_for_size(42, 7, 32, 64).is_none());
        assert!(r.cached_image_for_size(42, 8, 64, 32).is_none());
        assert!(r.cached_image_for_size(43, 7, 64, 32).is_none());
    }

    #[test]
    fn static_prefix_checkpoint_survives_a_frame_change() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let bg = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        let reformat = g.add_node(NodeKind::Reformat, [100.0, 0.0]);
        g.connect(bg, reformat, 0).unwrap();

        // Reformat's FHD preset creates a ~33 MB image even from a tiny
        // format, so give the snapshot cache enough room to keep it.
        let mut r = Renderer::with_limits(128 * 1024 * 1024, 4 * 1024 * 1024);
        let first = r.render(&g, reformat, 1, &fmt).unwrap();
        assert_eq!(r.checkpoints.len(), 1, "static Reformat must be snapshotted");

        // Drop the upstream frame cache without touching the checkpoint. The
        // next frame must be served by the snapshot and must not rebuild bg.
        let bg_key = (bg, 1, fmt.width as u32, fmt.height as u32);
        r.cache.remove(&bg_key);
        r.cache_order.retain(|k| *k != bg_key);

        let second = r.render(&g, reformat, 2, &fmt).unwrap();
        assert_eq!(first.px, second.px);
        assert!(
            !r.cache.keys().any(|k| k.0 == bg),
            "a static prefix must not be re-evaluated on the next frame"
        );
    }

    #[test]
    fn animated_prefix_is_not_checkpointed() {
        use crate::model::Interp;
        let fmt = tiny_format();
        let mut g = Graph::new();
        let bg = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        let p = g.node_mut(bg).unwrap().param_mut("color").unwrap();
        p.set_key(1.0, Value::Color([1.0, 0.0, 0.0, 1.0]), Interp::Linear);
        p.set_key(2.0, Value::Color([0.0, 1.0, 0.0, 1.0]), Interp::Linear);
        let reformat = g.add_node(NodeKind::Reformat, [100.0, 0.0]);
        g.connect(bg, reformat, 0).unwrap();

        let mut r = Renderer::with_limits(128 * 1024 * 1024, 4 * 1024 * 1024);
        let first = r.render(&g, reformat, 1, &fmt).unwrap();
        let second = r.render(&g, reformat, 2, &fmt).unwrap();
        assert_ne!(first.px, second.px, "keyed colour must still animate");
        assert!(
            r.checkpoints.is_empty(),
            "a time-dependent prefix must keep using frame-addressed cache"
        );
    }

    #[test]
    fn editing_an_upstream_node_drops_the_snapshot() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let bg = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        let merge = g.add_node(NodeKind::Merge, [100.0, 0.0]);
        g.connect(bg, merge, 0).unwrap();

        let mut r = Renderer::with_limits(4 * 1024 * 1024, 4 * 1024 * 1024);
        let before = r.render(&g, merge, 1, &fmt).unwrap();
        assert_eq!(r.checkpoints.len(), 1, "static Merge must be snapshotted");

        g.node_mut(bg).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.0, 1.0, 0.0, 1.0]);
        r.invalidate_from(&g, bg);
        assert!(r.checkpoints.is_empty(), "an edit must invalidate snapshots");

        let after = r.render(&g, merge, 1, &fmt).unwrap();
        assert_ne!(before.px, after.px);
    }

    #[test]
    fn editing_a_downstream_node_keeps_upstream_checkpoints() {
        let fmt = tiny_format();
        let mut g = Graph::new();
        let bg = colour_background(&mut g, [1.0, 0.0, 0.0, 1.0]);
        let merge = g.add_node(NodeKind::Merge, [100.0, 0.0]);
        g.connect(bg, merge, 0).unwrap();
        let reformat = g.add_node(NodeKind::Reformat, [200.0, 0.0]);
        g.connect(merge, reformat, 0).unwrap();
        {
            let node = g.node_mut(reformat).unwrap();
            node.param_mut("preset").unwrap().value = Value::Enum(0);
            node.param_mut("width").unwrap().value = Value::Int(8);
            node.param_mut("height").unwrap().value = Value::Int(8);
        }

        let mut r = Renderer::with_limits(64 * 1024 * 1024, 4 * 1024 * 1024);
        r.render(&g, reformat, 1, &fmt).unwrap();
        assert_eq!(r.checkpoints.len(), 2, "Merge and Reformat are static prefixes");
        assert!(r.checkpoints.keys().any(|(id, _)| *id == merge));
        assert!(r.checkpoints.keys().any(|(id, _)| *id == reformat));

        // Editing the downstream Reformat must not throw away the upstream
        // Merge snapshot, which is still pixel-identical.
        g.node_mut(reformat).unwrap().param_mut("width").unwrap().value = Value::Int(6);
        r.invalidate_from(&g, reformat);
        assert_eq!(r.checkpoints.len(), 1);
        assert!(r.checkpoints.keys().any(|(id, _)| *id == merge));
        assert!(r.checkpoint_bytes > 0);

        r.render(&g, reformat, 1, &fmt).unwrap();
        assert_eq!(r.checkpoints.len(), 2);

        // Editing the upstream background invalidates both prefixes.
        g.node_mut(bg).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.0, 1.0, 0.0, 1.0]);
        r.invalidate_from(&g, bg);
        assert!(r.checkpoints.is_empty());
        assert_eq!(r.checkpoint_bytes, 0);
    }

}

