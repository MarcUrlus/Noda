use serde::{Deserialize, Serialize};

use super::graph::{
    Node, MULTIMERGE_BG_SLOT, MULTIMERGE_FG_START, MULTIMERGE_MAX_FOREGROUNDS,
    MULTIMERGE_PAIR_STRIDE,
};
use super::param::{ExpressionLanguage, MaskPoint, Param, Value};

/// Blend modes shared by Merge and each MultiMerge foreground. Keeping the
/// list in one place stops the two nodes drifting apart.
pub const MERGE_BLEND_OPTIONS: &[&str] = &[
    "Over",
    "In",
    "Out",
    "Atop",
    "Xor",
    "Plus",
    "Minus",
    "Multiply",
    "Screen",
    "Overlay",
    "Darken",
    "Lighten",
    "Difference",
    "Exclusion",
    "Hard Light",
    "Soft Light",
    "Color Dodge",
    "Color Burn",
];

/// Key of a MultiMerge foreground's blend knob. Foregrounds are zero-based.
pub fn multimerge_blend_key(index: usize) -> String {
    format!("fg{index}_blend")
}

/// Resolution presets offered by Reformat. Index 0 is the state of the custom
/// Width/Height fields; every other entry writes both fields when selected.
pub const REFORMAT_PRESET_OPTIONS: &[&str] = &[
    "Custom", "480p", "576p", "720p", "1440p", "FHD", "2K", "UHD", "4K", "8K",
];

/// Reformat's Type modes. Scale was removed: resize by choosing a format, not
/// by a separate multiplier pair.
pub const REFORMAT_TYPE_OPTIONS: &[&str] = &[
    "Project", "Box", "Width", "Height", "Fit", "Fill", "Distort",
];

pub fn reformat_preset_dimensions(index: usize) -> Option<(i32, i32)> {
    match index {
        1 => Some((854, 480)),
        2 => Some((1024, 576)),
        3 => Some((1280, 720)),
        4 => Some((2560, 1440)),
        5 => Some((1920, 1080)),
        6 => Some((2048, 1080)),
        7 => Some((3840, 2160)),
        8 => Some((4096, 2160)),
        9 => Some((7680, 4320)),
        _ => None,
    }
}

pub fn reformat_preset_index(width: i32, height: i32) -> usize {
    (1..REFORMAT_PRESET_OPTIONS.len())
        .find(|&i| reformat_preset_dimensions(i) == Some((width, height)))
        .unwrap_or(0)
}

/// Key of a MultiMerge foreground's opacity knob. Foregrounds are zero-based.
pub fn multimerge_opacity_key(index: usize) -> String {
    format!("fg{index}_opacity")
}

/// Channel used by the matte paired with a MultiMerge foreground.
pub fn multimerge_mask_channel_key(index: usize) -> String {
    format!("fg{index}_mask_channel")
}

/// Invert flag of the matte paired with a MultiMerge foreground.
pub fn multimerge_mask_invert_key(index: usize) -> String {
    format!("fg{index}_mask_invert")
}

/// Number of foreground pairs in a MultiMerge with `slot_count` total inputs.
pub fn multimerge_foreground_count(slot_count: usize) -> usize {
    let pairs = slot_count.saturating_sub(MULTIMERGE_FG_START);
    pairs / MULTIMERGE_PAIR_STRIDE + usize::from(pairs % MULTIMERGE_PAIR_STRIDE != 0)
}

/// Pattern and search windows are measured independently in image pixels.
/// A two-channel param lets the viewer's edge handles change one axis without
/// the other, while corner handles scale both in step.
fn pixel_size(key: &str, label: &str, size: [f32; 2], min: f32) -> Param {
    let mut p = Param::vec2(key, label, size);
    p.min = min;
    p.max = 2000.0;
    p.step = 1.0;
    p
}

/// Float knob with an explicit slider step, used by the texture generators.
fn stepped_float(
    key: &str,
    label: &str,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    group: &str,
) -> Param {
    let mut p = Param::float(key, label, value, min, max);
    p.step = step;
    p.group(group)
}

/// Resting layout for a GridWarp mesh. Kept here so the node defaults, the
/// inspector's Resize/Reset actions and project migration all agree on one
/// normalised grid.
/// Identity Warp curve for Retime: output time equals input time.
pub fn retime_identity_warp() -> Vec<MaskPoint> {
    vec![
        MaskPoint::new([0.0, 0.0], 0.0),
        MaskPoint::new([1.0, 1.0], 0.0),
    ]
}

pub fn grid_warp_points(cols: usize, rows: usize) -> Vec<MaskPoint> {
    let cols = cols.clamp(2, 16);
    let rows = rows.clamp(2, 16);
    (0..rows)
        .flat_map(|r| {
            (0..cols).map(move |c| {
                MaskPoint::new(
                    [
                        c as f32 / (cols - 1) as f32,
                        r as f32 / (rows - 1) as f32,
                    ],
                    0.0,
                )
            })
        })
        .collect()
}

/// Maximum excursion of a GridWarp point from its authored lattice position,
/// in cells. Keeping every point inside its cell neighbourhood prevents the
/// inverse solve from folding adjacent cells into each other.
pub const GRID_WARP_CELL_EXCURSION: f32 = 0.6;

/// Clamp an animated or damaged GridWarp mesh back around its authored grid.
/// The renderer, the viewer overlay and project loading all use this same
/// rule, so what the artist sees is what actually renders.
pub fn clamp_grid_warp_points(points: &[MaskPoint], cols: usize, rows: usize) -> Vec<MaskPoint> {
    let cols = cols.clamp(2, 16);
    let rows = rows.clamp(2, 16);
    if points.len() != cols * rows {
        return points.to_vec();
    }
    let max_dx = GRID_WARP_CELL_EXCURSION / (cols - 1) as f32;
    let max_dy = GRID_WARP_CELL_EXCURSION / (rows - 1) as f32;
    points
        .iter()
        .enumerate()
        .map(|(i, point)| {
            let authored_x = (i % cols) as f32 / (cols - 1) as f32;
            let authored_y = (i / cols) as f32 / (rows - 1) as f32;
            let mut out = point.clone();
            out.pos = [
                if point.pos[0].is_finite() {
                    authored_x + (point.pos[0] - authored_x).clamp(-max_dx, max_dx)
                } else {
                    authored_x
                },
                if point.pos[1].is_finite() {
                    authored_y + (point.pos[1] - authored_y).clamp(-max_dy, max_dy)
                } else {
                    authored_y
                },
            ];
            out
        })
        .collect()
}

fn lerp_pair(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
    ]
}

fn bilerp_pair(
    top_left: [f32; 2],
    top_right: [f32; 2],
    bottom_left: [f32; 2],
    bottom_right: [f32; 2],
    tx: f32,
    ty: f32,
) -> [f32; 2] {
    lerp_pair(
        lerp_pair(top_left, top_right, tx),
        lerp_pair(bottom_left, bottom_right, tx),
        ty,
    )
}

/// Infer the lattice that produced `point_count` points. Prefers dimensions
/// close to the requested hint, so a Rows-only or Columns-only edit keeps the
/// unambiguous source resolution when an old UI hint is unavailable.
pub fn grid_dims_for_point_count(
    point_count: usize,
    hint_cols: usize,
    hint_rows: usize,
) -> Option<[usize; 2]> {
    if point_count < 4 || point_count > 256 {
        return None;
    }
    let distance = |a: usize, b: usize| if a > b { a - b } else { b - a };
    let mut best: Option<([usize; 2], usize)> = None;
    for rows in 2..=16 {
        if point_count % rows != 0 {
            continue;
        }
        let cols = point_count / rows;
        if !(2..=16).contains(&cols) {
            continue;
        }
        let score = distance(cols, hint_cols) + distance(rows, hint_rows);
        if best.map(|(_, best_score)| score < best_score).unwrap_or(true) {
            best = Some(([cols, rows], score));
        }
    }
    best.map(|(dims, _)| dims)
}

/// Resample a GridWarp mesh from one lattice to another. Nearest-neighbour
/// copying collapsed interior points whenever the new grid was denser than
/// the old one — a 2x2 flat mesh resized to 7x4 became only two distinct rows.
/// Bilinear interpolation keeps flat grids flat and preserves the artist's
/// deformation on genuinely edited meshes.
pub fn resample_grid_points(
    points: &[MaskPoint],
    from_cols: usize,
    from_rows: usize,
    to_cols: usize,
    to_rows: usize,
) -> Vec<MaskPoint> {
    let fc = from_cols.clamp(2, 16);
    let fr = from_rows.clamp(2, 16);
    let tc = to_cols.clamp(2, 16);
    let tr = to_rows.clamp(2, 16);
    if points.len() != fc * fr {
        return grid_warp_points(tc, tr);
    }

    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    (0..tr)
        .flat_map(|r| {
            let gy = r as f32 / (tr - 1) as f32 * (fr - 1) as f32;
            let r0 = gy.floor() as usize;
            let r1 = (r0 + 1).min(fr - 1);
            let ty = gy - r0 as f32;
            (0..tc).map(move |c| {
                let gx = c as f32 / (tc - 1) as f32 * (fc - 1) as f32;
                let c0 = gx.floor() as usize;
                let c1 = (c0 + 1).min(fc - 1);
                let tx = gx - c0 as f32;
                let p00 = &points[r0 * fc + c0];
                let p10 = &points[r0 * fc + c1];
                let p01 = &points[r1 * fc + c0];
                let p11 = &points[r1 * fc + c1];
                MaskPoint {
                    pos: bilerp_pair(p00.pos, p10.pos, p01.pos, p11.pos, tx, ty),
                    falloff: lerp(
                        lerp(p00.falloff, p10.falloff, tx),
                        lerp(p01.falloff, p11.falloff, tx),
                        ty,
                    ),
                    in_handle: bilerp_pair(
                        p00.in_handle,
                        p10.in_handle,
                        p01.in_handle,
                        p11.in_handle,
                        tx,
                        ty,
                    ),
                    out_handle: bilerp_pair(
                        p00.out_handle,
                        p10.out_handle,
                        p01.out_handle,
                        p11.out_handle,
                        tx,
                        ty,
                    ),
                    smooth: p00.smooth,
                    track_confidence: lerp(
                        lerp(p00.track_confidence, p10.track_confidence, tx),
                        lerp(p01.track_confidence, p11.track_confidence, tx),
                        ty,
                    ),
                }
            })
        })
        .collect()
}

/// Shared GridWarp wiggle control. The value is measured in output pixels;
/// the generated expression divides it by the smaller image dimension before
/// adding it to the normalised 0..1 mesh points, so 20 px is a light warp and
/// 50 px is the largest intended deformation.
pub const GRID_WIGGLE_AMOUNT_KEY: &str = "wiggle_amount";
pub const GRID_WIGGLE_AMOUNT_DEFAULT: f32 = 20.0;
pub const GRID_WIGGLE_AMOUNT_MAX: f32 = 50.0;

pub fn grid_wiggle_amount_param() -> Param {
    let mut param = Param::float(
        GRID_WIGGLE_AMOUNT_KEY,
        "Wiggle Amount (px)",
        GRID_WIGGLE_AMOUNT_DEFAULT,
        0.0,
        GRID_WIGGLE_AMOUNT_MAX,
    );
    param.step = 1.0;
    param.group("Animation")
}

/// Add the visible amplitude control the first Wiggle preset is bound to.
/// Returns true only when the parameter was actually created.
pub fn ensure_grid_wiggle_amount(node: &mut Node) -> bool {
    if node.param(GRID_WIGGLE_AMOUNT_KEY).is_some() {
        return false;
    }
    node.params.push(grid_wiggle_amount_param());
    true
}

pub fn set_grid_wiggle_amount(node: &mut Node, amount: f32) -> bool {
    let added = ensure_grid_wiggle_amount(node);
    let amount = amount.clamp(0.0, GRID_WIGGLE_AMOUNT_MAX);
    if let Some(param) = node.param_mut(GRID_WIGGLE_AMOUNT_KEY) {
        let mut changed = added;
        // Version 18 files carry the old normalised knob; refresh its metadata
        // whenever a preset or migration touches it.
        if param.label != "Wiggle Amount (px)" {
            param.label = "Wiggle Amount (px)".into();
            changed = true;
        }
        if (param.min - 0.0).abs() > f32::EPSILON {
            param.min = 0.0;
            changed = true;
        }
        if (param.max - GRID_WIGGLE_AMOUNT_MAX).abs() > f32::EPSILON {
            param.max = GRID_WIGGLE_AMOUNT_MAX;
            changed = true;
        }
        if (param.step - 1.0).abs() > f32::EPSILON {
            param.step = 1.0;
            changed = true;
        }
        if (param.value.as_f32() - amount).abs() > f32::EPSILON {
            param.value = Value::Float(amount);
            changed = true;
        }
        changed
    } else {
        added
    }
}

/// Both expression languages can read the owning node's parameters, so the
/// preset never has to bake a literal amplitude into the expression text.
/// Grid points are normalised, so the pixel control is divided by the smaller
/// image dimension before it reaches `wiggle`.
pub fn grid_wiggle_expression(language: ExpressionLanguage) -> String {
    match language {
        ExpressionLanguage::Native => format!(
            "wiggle(3, thisnode.{} / min(width, height), 1, 0.5)",
            GRID_WIGGLE_AMOUNT_KEY
        ),
        ExpressionLanguage::Python => format!(
            "wiggle(3, thisnode[\"{}\"] / min(width, height), 1, 0.5)",
            GRID_WIGGLE_AMOUNT_KEY
        ),
    }
}

/// Apply the subtle GridWarp wiggle preset, creating or updating the shared
/// amplitude parameter and pointing the point expression at it.
pub fn set_grid_wiggle(node: &mut Node, language: ExpressionLanguage, amount: f32) -> bool {
    let mut changed = set_grid_wiggle_amount(node, amount);
    if let Some(param) = node.param_mut("points") {
        let next = grid_wiggle_expression(language);
        if param.expression.as_deref() != Some(next.as_str()) {
            param.expression = Some(next);
            changed = true;
        }
    }
    changed
}

/// GridWarp wave controls. Amplitude stays in output pixels like Wiggle, while
/// Cycles, Speed and Axis stay live: the generated expression reads them from
/// the node on every frame, so changing Axis does not require reapplying.
pub const GRID_WAVE_AMOUNT_KEY: &str = "wave_amount";
pub const GRID_WAVE_CYCLES_KEY: &str = "wave_cycles";
pub const GRID_WAVE_SPEED_KEY: &str = "wave_speed";
pub const GRID_WAVE_AXIS_KEY: &str = "wave_axis";
pub const GRID_WAVE_AMOUNT_DEFAULT: f32 = 20.0;
pub const GRID_WAVE_AMOUNT_MAX: f32 = 50.0;
pub const GRID_WAVE_CYCLES_DEFAULT: f32 = 2.0;
pub const GRID_WAVE_SPEED_DEFAULT: f32 = 0.5;
pub const GRID_WAVE_AXIS_OPTIONS: &[&str] = &["Both", "X", "Y"];

/// 3D Text geometry path. `Mesh` turns the glyph outlines into real triangles
/// so the text has caps, side walls and outline normals. `Legacy` keeps the
/// historical stack of offset text plates; it exists so projects written before
/// the mesh path render exactly as they did.
pub const TEXT_GEOMETRY_KEY: &str = "geometry";
pub const TEXT_GEOMETRY_MESH: usize = 0;
pub const TEXT_GEOMETRY_LEGACY: usize = 1;
pub const TEXT_GEOMETRY_OPTIONS: &[&str] = &["Mesh", "Legacy"];

/// Segments per quarter-circle of the swept bevel profile — Blender's curve
/// bevel resolution. 1 gives a plain chamfer, 4 the rounded shoulder Blender
/// defaults to, and more than that is rarely worth the triangles.
pub const TEXT_BEVEL_RESOLUTION_KEY: &str = "bevel_resolution";
pub const TEXT_BEVEL_RESOLUTION_DEFAULT: i32 = 4;

/// How the mesh text is shaded. `Unlit` reproduces the historical plate: the
/// authored colour reaches the image unchanged. `Lit` treats the text as a PBR
/// surface, so 3D Lights colour it and it darkens when nothing lights it.
pub const TEXT_SHADING_KEY: &str = "shading";
pub const TEXT_SHADING_UNLIT: usize = 0;
pub const TEXT_SHADING_LIT: usize = 1;
pub const TEXT_SHADING_OPTIONS: &[&str] = &["Unlit", "Lit"];

pub fn grid_wave_amount_param() -> Param {
    let mut param = Param::float(
        GRID_WAVE_AMOUNT_KEY,
        "Wave Amount (px)",
        GRID_WAVE_AMOUNT_DEFAULT,
        0.0,
        GRID_WAVE_AMOUNT_MAX,
    );
    param.step = 1.0;
    param.group("Animation")
}

pub fn grid_wave_cycles_param() -> Param {
    let mut param = Param::float(
        GRID_WAVE_CYCLES_KEY,
        "Wave Cycles",
        GRID_WAVE_CYCLES_DEFAULT,
        0.25,
        8.0,
    );
    param.step = 0.25;
    param.group("Animation")
}

pub fn grid_wave_speed_param() -> Param {
    let mut param = Param::float(
        GRID_WAVE_SPEED_KEY,
        "Wave Speed (Hz)",
        GRID_WAVE_SPEED_DEFAULT,
        -4.0,
        4.0,
    );
    param.step = 0.1;
    param.group("Animation")
}

pub fn grid_wave_axis_param() -> Param {
    Param::enumeration(GRID_WAVE_AXIS_KEY, "Wave Axis", 0, GRID_WAVE_AXIS_OPTIONS)
        .group("Animation")
}

/// Create every control the Wave expression reads. Existing controls are left
/// untouched so artist edits and keys survive reapplying the preset.
pub fn ensure_grid_wave_params(node: &mut Node) -> bool {
    let mut changed = false;
    for param in [
        grid_wave_amount_param(),
        grid_wave_cycles_param(),
        grid_wave_speed_param(),
        grid_wave_axis_param(),
    ] {
        if node.param(&param.key).is_none() {
            node.params.push(param);
            changed = true;
        }
    }
    changed
}

/// A Python list comprehension is required here: native `sin()` is scalar and
/// cannot see each point's x/y. Axis `0` moves both coordinates, `1` moves X
/// only, and `2` moves Y only. All four controls are read live from `thisnode`.
pub fn grid_wave_expression() -> String {
    let amp = format!(
        "thisnode[\"{}\"] / min(width, height)",
        GRID_WAVE_AMOUNT_KEY
    );
    let envelope = "math.sin(math.pi * x) * math.sin(math.pi * y)";
    let x_phase = format!(
        "thisnode[\"{cycles}\"] * 2 * math.pi * y + thisnode[\"{speed}\"] * 2 * math.pi * time + math.pi / 2",
        cycles = GRID_WAVE_CYCLES_KEY,
        speed = GRID_WAVE_SPEED_KEY
    );
    let y_phase = format!(
        "thisnode[\"{cycles}\"] * 2 * math.pi * x + thisnode[\"{speed}\"] * 2 * math.pi * time",
        cycles = GRID_WAVE_CYCLES_KEY,
        speed = GRID_WAVE_SPEED_KEY
    );
    format!(
        "[(x + ({amp} * {envelope} * math.sin({x_phase}) if thisnode[\"{axis}\"] != 2 else 0.0), y + ({amp} * {envelope} * math.sin({y_phase}) if thisnode[\"{axis}\"] != 1 else 0.0), f) for x, y, f in value]",
        amp = amp,
        envelope = envelope,
        x_phase = x_phase,
        y_phase = y_phase,
        axis = GRID_WAVE_AXIS_KEY
    )
}

/// Apply the Wave preset, creating its controls and replacing the point
/// expression with one that follows them live.
pub fn set_grid_wave(node: &mut Node) -> bool {
    let mut changed = ensure_grid_wave_params(node);
    if let Some(param) = node.param_mut("points") {
        let next = grid_wave_expression();
        if param.expression.as_deref() != Some(next.as_str()) {
            param.expression = Some(next);
            changed = true;
        }
        if param.expression_language != ExpressionLanguage::Python {
            param.expression_language = ExpressionLanguage::Python;
            changed = true;
        }
    }
    changed
}

/// Vec2 helper for the Natron-style centre/asymmetric controls, whose useful
/// range is in units of half the largest image dimension rather than pixels.
fn lens_vec2_param(key: &str, label: &str, v: [f32; 2], min: f32, max: f32, step: f32) -> Param {
    let mut param = Param::vec2(key, label, v);
    param.min = min;
    param.max = max;
    param.step = step;
    param
}

/// Every operator class. Names follow the classic compositing vocabulary
/// (Merge, AdjustHSV, Transform, FileIn ...) rather than Fusion's (Merge,
/// Blur, ColorCorrector, Loader) so the UI reads like the reference.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeKind {
    // Image
    FileIn,
    FileOut,
    Background,
    ColorWheel,
    Ramp,
    Noise,
    Checkerboard,
    DrawMask,
    /// Natron-style layered rotoscoping shape generator.
    Roto,
    /// WizaM: classical stroke-guided matte extraction. V1 uses local colour
    /// models and a graph cut; no AI model or network access is involved.
    RotoBrush,
    Text,
    /// Pass-through node that locks the viewer to its input while other nodes
    /// are selected and edited.
    Viewer,
    // Color
    Add,
    Brightness,
    ContrastLum,
    ContrastRGB,
    Gamma,
    Invert,
    Fade,
    Expand,
    Compress,
    Clamp,
    AdjustHSV,
    /// Legacy node kept only so old projects deserialize. Migrated to
    /// AdjustHSV on load; it is no longer offered in the tool catalog.
    HueCurves,
    ColorCorrect,
    ColorSpace,
    /// Parametric black/mid/white lookup curve per channel.
    ColorLookup,
    /// Black point / white point grade with multiply, offset and gamma.
    Grade,
    /// Native film emulation: grain, halation, bleach bypass, gate weave,
    /// vignette, dust, tint and a `.cube` LUT stage.
    FilmLook,
    /// Rearrange RGBA channels from one or two inputs.
    #[serde(alias = "Shuffle")]
    ChannelsManager,
    /// Remove red/green/blue or secondary tints, optionally extracting a matte.
    ColorSuppress,
    /// Scale colour saturation around a selectable luminance.
    Saturation,
    // Filter
    Blur,
    Sharpen,
    Glow,
    Defocus,
    /// Morphological erosion or dilation with a rectangular structuring element.
    Erode,
    /// Warp an image with a separate UV displacement map.
    IDistort,
    /// Motion-blur an image along an underlying transform.
    DirectionalBlur,
    /// Average scaled copies of an image around a light centre.
    Godray,
    /// Soften detail by reducing local Laplacian contrast.
    Soften,
    /// Warp an image through an editable spline grid drawn on the viewer.
    GridWarp,
    /// Four-tab deformer combining Heat Distortion, IDistort, Wobble and Wave.
    Deform,
    /// Displace pixels with an evolving procedural noise field.
    HeatDistortion,
    /// Natron LensDistortion-style radial/anamorphic lens warp. The misspelled
    /// class name matches Noda's historical `HeatDistorsion` asset naming.
    LensDistorsion,
    /// Natron STMap-style remap driven by normalized U/V values.
    STMap,
    /// Natron ContactSheet-style tiled grid of clips and/or frames.
    ContactSheet,
    /// Natron Retime-style speed and warp-curve time remap.
    Retime,
    /// Natron CImg-style gradient edge detector.
    EdgeDetect,
    /// Generates a monocular relative-depth plate from an image or movie frame.
    /// The ONNX model and runtime are supplied by the artist; nothing is bundled.
    #[serde(alias = "Depth Map", alias = "Depth Map Generator")]
    DepthMap,
    /// Generates a tangent-space normal-map plate from a height source. No
    /// model or runtime is needed; slopes are estimated with Sobel or Scharr.
    #[serde(alias = "Normal Map", alias = "Normal Map Generator")]
    NormalMap,
    /// Lightweight 2D relight driven by a border light, a normal plate and depth.
    #[serde(alias = "Relight", alias = "Relight 2D")]
    Relight2D,
    /// Temporal and spatial noise reduction with motion and edge rejection.
    #[serde(alias = "DeGrain")]
    Degrain,
    /// Natron-style external project reference, rendered live or from a sequence.
    Precomp,
    /// Blender-style Normalize: remap a scalar channel to 0..1 from the
    /// in-range minimum and maximum. Primarily used on Blender Depth passes.
    Normalize,
    // Key
    LumaKey,
    ChromaKey,
    DiffKey,
    /// Natron PIK / Nuke IBK style clean-plate keyer.
    Speck,
    /// PIKColor-style pseudo clean plate generator for Speck's C input.
    SpeckColor,
    /// Generate a matte from Cryptomatte channels in an EXR.
    Cryptomatte,
    /// Wrap blurred background light around the foreground's alpha edge.
    Lightwrap,
    // Layer
    #[serde(alias = "Over")]
    Merge,
    /// Sequential compositor with one BG, up to ten FG inputs and a per-input
    /// blend/opacity pair. Each FG merges over the previous result.
    MultiMerge,
    KeyMix,
    /// Depth-sorted composite of two layers using a selected channel as Z.
    ZCompose,
    /// Convert a deep image to a flat premultiplied image.
    DeepToFlat,
    /// Turn a flat image (and optional Z plane) into a one-sample deep image.
    DeepFromFlat,
    /// Depth-sorted merge of two deep or flat images, with optional holdout.
    DeepMerge,
    /// Cap the number of samples per pixel while preserving coverage.
    DeepCompress,
    /// Cut deep samples behind a holdout surface or flat matte.
    DeepHoldout,
    DeepTransform,
    DeepBlur,
    /// Hold one input frame, or a subsampled run of frames, indefinitely.
    FrameHold,
    /// Multiply RGB by alpha, converting straight colour to premultiplied.
    Premult,
    /// Divide RGB by alpha, converting premultiplied colour to straight.
    Unpremult,
    /// Selects one of any number of inputs; the selector can be keyed per frame.
    Switch,
    // Transform
    /// Combined translate, rotate and scale around a centre.
    Transform,
    /// Legacy node kept only so old projects deserialize. Migrated on load.
    Move2D,
    /// Legacy node kept only so old projects deserialize. Migrated on load.
    Rotate,
    /// Legacy node kept only so old projects deserialize. Migrated on load.
    Scale,
    CornerPin,
    /// Cut the image to a rectangle, optionally reframing the output format.
    Crop,
    /// Resize the image to another format, box or scale factor.
    Reformat,
    /// Tracks user-placed features through a shot and turns their motion
    /// into a translate/affine transform (or its inverse for stabilising).
    Tracking2D,
    /// Tracks a planar surface from a four-corner selection and outputs a
    /// homography, inverse stabilisation or centroid translation.
    PlanarTracker,
    /// Instance of a reusable custom tool saved as a `.custools` file.
    Custools,
    // 3D
    /// A placed camera: position, rotation, lens and clipping.
    Camera3D,
    /// Matchmoving solver that turns authored 2D tracks into keyed camera motion.
    CameraTracker3D,
    /// A camera-like object that projects its IMG plate onto every object in
    /// the scene. Fusion/Nuke-style texture projection, carried by 3D Scene.
    Projector3D,
    /// A light placed in the 3D scene: point, direct, ambient, area or spot.
    /// Its icon comes from the matching OBJ mesh or, for Spot, a generated cone.
    Light3D,
    /// A textured quad in 3D space — the plane object of a 3D Scene. Its image
    /// output is its texture, so it can still be used as an ordinary 2D source.
    Card3D,
    /// Hub that gathers plane objects, transforms and cameras into one 3D
    /// scene, the way Fusion's 3D merge collects the elements of a shot.
    Scene3D,
    /// Parent transform for 3D geometry, the equivalent of an Axis.
    Transform3D,
    /// An imported model — `.glb`, `.gltf`, `.obj`, `.fbx` or `.abc` — with its
    /// own materials, placed as geometry in the 3D scene. Its Material input
    /// accepts a 3D Material. FBX, glTF and Alembic models keep their animated
    /// transforms.
    Model3D,
    /// Reusable material description for 3D objects. PBR is the first family;
    /// the Material Type control leaves room for other families later.
    Material3D,
    /// Blender-style 3D text object: editable body rasterised into a textured
    /// plane with optional layered extrusion.
    Text3D,
    /// Deterministic CPU particle emitter placed in the 3D scene.
    Particle3D,
    /// OpenVDB volume sequence from Embergen, Houdini or Blender.
    VdbIn,
    /// Renders the 3D subgraph feeding its Scene input through its Camera input.
    ScanlineRender,
    /// Progressive WGSL path tracer for the compiled 3D subgraph.
    RaytraceRender,
    /// Nuke-style relight driven by a 3D camera and Normal / Z / Position AOVs.
    #[serde(alias = "Relight 3D")]
    Relight3D,
    // Third-party
    Ofx,
    /// Invisible pass-through used to bend a connection in the node graph.
    Null,
    /// Graph-only frame that groups nodes, carries a comment and can move the
    /// nodes it contains. It has no image inputs or outputs.
    Backdrop,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Category {
    Image,
    Color,
    Filter,
    Key,
    Layer,
    Deep,
    Transform,
    ThreeD,
    Other,
    Ofx,
}

impl Category {
    pub const ALL: [Category; 10] = [
        Category::Image,
        Category::Color,
        Category::Filter,
        Category::Key,
        Category::Layer,
        Category::Deep,
        Category::Transform,
        Category::ThreeD,
        Category::Other,
        Category::Ofx,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Category::Image => "Image",
            Category::Color => "Color",
            Category::Filter => "Filter",
            Category::Key => "Key",
            Category::Layer => "Layer",
            Category::Deep => "Deep",
            Category::Transform => "Transform",
            Category::ThreeD => "3D",
            Category::Other => "Other",
            Category::Ofx => "OFX",
        }
    }
    pub fn hotkey(self) -> &'static str {
        match self {
            Category::Image => "I",
            Category::Color => "C",
            Category::Filter => "F",
            Category::Key => "K",
            Category::Layer => "L",
            Category::Deep => "P",
            Category::Transform => "T",
            Category::ThreeD => "D",
            Category::Other => "O",
            Category::Ofx => "X",
        }
    }
    /// Header / node tint, loosely matching the classic palette.
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Category::Image => [122, 42, 42],
            Category::Color => [58, 78, 112],
            Category::Filter => [44, 92, 92],
            Category::Key => [58, 96, 58],
            Category::Layer => [86, 66, 110],
            // Dark burnt orange matching the Deep shelf artwork (#472C18).
            Category::Deep => [71, 44, 24],
            Category::Transform => [118, 84, 40],
            // A cool blue-grey, distinct from the warm Transform tint because
            // a 3D branch is a different kind of geometry, not another 2D move.
            Category::ThreeD => [62, 84, 108],
            Category::Other => [92, 92, 104],
            Category::Ofx => [72, 96, 118],
        }
    }
}

/// Temporary distribution gates for the three workstreams that are still in
/// progress. Gated kinds stay in [`NodeKind::ALL`] so saved projects and their
/// legacy aliases still round-trip, but this build neither offers nor runs
/// them. Flip the relevant constant to `true` in a development build to
/// restore that workstream.
pub const CAMERA_TRACKER_3D_ENABLED: bool = false;
pub const PARTICLE_3D_ENABLED: bool = true;
pub const VDB_ENABLED: bool = cfg!(feature = "vdb-preview");
pub const RAYTRACE_RENDER_ENABLED: bool = true;

impl NodeKind {
    pub const ALL: [NodeKind; 99] = [
        NodeKind::FileIn,
        NodeKind::FileOut,
        NodeKind::Background,
        NodeKind::ColorWheel,
        NodeKind::Ramp,
        NodeKind::Noise,
        NodeKind::Checkerboard,
        NodeKind::Roto,
        NodeKind::RotoBrush,
        NodeKind::Text,
        NodeKind::Viewer,
        NodeKind::Add,
        NodeKind::Brightness,
        NodeKind::ContrastLum,
        NodeKind::ContrastRGB,
        NodeKind::Gamma,
        NodeKind::Invert,
        NodeKind::Fade,
        NodeKind::Expand,
        NodeKind::Compress,
        NodeKind::Clamp,
        NodeKind::AdjustHSV,
        NodeKind::ColorCorrect,
        NodeKind::ColorSpace,
        NodeKind::ColorLookup,
        NodeKind::Grade,
        NodeKind::FilmLook,
        NodeKind::ChannelsManager,
        NodeKind::ColorSuppress,
        NodeKind::Saturation,
        NodeKind::Blur,
        NodeKind::Sharpen,
        NodeKind::Glow,
        NodeKind::Defocus,
        NodeKind::Erode,
        NodeKind::IDistort,
        NodeKind::DirectionalBlur,
        NodeKind::Godray,
        NodeKind::Soften,
        NodeKind::GridWarp,
        NodeKind::Deform,
        NodeKind::HeatDistortion,
        NodeKind::LensDistorsion,
        NodeKind::STMap,
        NodeKind::ContactSheet,
        NodeKind::Retime,
        NodeKind::EdgeDetect,
        NodeKind::DepthMap,
        NodeKind::NormalMap,
        NodeKind::Relight2D,
        NodeKind::Degrain,
        NodeKind::Precomp,
        NodeKind::Normalize,
        NodeKind::LumaKey,
        NodeKind::ChromaKey,
        NodeKind::DiffKey,
        NodeKind::Speck,
        NodeKind::SpeckColor,
        NodeKind::Cryptomatte,
        NodeKind::Lightwrap,
        NodeKind::Merge,
        NodeKind::MultiMerge,
        NodeKind::KeyMix,
        NodeKind::ZCompose,
        NodeKind::DeepToFlat,
        NodeKind::DeepFromFlat,
        NodeKind::DeepMerge,
        NodeKind::DeepCompress,
        NodeKind::DeepHoldout,
        NodeKind::DeepTransform,
        NodeKind::DeepBlur,
        NodeKind::FrameHold,
        NodeKind::Premult,
        NodeKind::Unpremult,
        NodeKind::Switch,
        NodeKind::Transform,
        NodeKind::CornerPin,
        NodeKind::Crop,
        NodeKind::Reformat,
        NodeKind::Tracking2D,
        NodeKind::PlanarTracker,
        NodeKind::Custools,
        NodeKind::Camera3D,
        NodeKind::CameraTracker3D,
        NodeKind::Projector3D,
        NodeKind::Light3D,
        NodeKind::Card3D,
        NodeKind::Scene3D,
        NodeKind::Transform3D,
        NodeKind::Model3D,
    NodeKind::Material3D,
    // Blender-style 3D text object: editable body rasterised into a textured
    // plane with optional layered extrusion.
    NodeKind::Text3D,
    // Deterministic CPU particle emitter.
    NodeKind::Particle3D,
    // Sparse volumetric grid sequence (OpenVDB).
    NodeKind::VdbIn,
    NodeKind::ScanlineRender,
    NodeKind::RaytraceRender,
    NodeKind::Relight3D,
        NodeKind::Ofx,
        NodeKind::Backdrop,
    ];

    pub fn class_name(self) -> &'static str {
        match self {
            NodeKind::FileIn => "FileIn",
            NodeKind::FileOut => "FileOut",
            NodeKind::Background => "Background",
            NodeKind::ColorWheel => "ColorWheel",
            NodeKind::Ramp => "Ramp",
            NodeKind::Noise => "Noise",
            NodeKind::Checkerboard => "Checkerboard",
            NodeKind::Add => "Add",
            NodeKind::Brightness => "Brightness",
            NodeKind::ContrastLum => "ContrastLum",
            NodeKind::ContrastRGB => "ContrastRGB",
            NodeKind::Gamma => "Gamma",
            NodeKind::Invert => "Invert",
            NodeKind::Fade => "Fade",
            NodeKind::Expand => "Expand",
            NodeKind::Compress => "Compress",
            NodeKind::Clamp => "Clamp",
            NodeKind::AdjustHSV => "AdjustHSV",
            NodeKind::HueCurves => "HueCurves",
            NodeKind::ColorCorrect => "ColorCorrect",
            NodeKind::ColorSpace => "ColorSpace",
            NodeKind::ColorLookup => "ColorLookup",
            NodeKind::Grade => "Grade",
            NodeKind::FilmLook => "FilmLook",
            NodeKind::ChannelsManager => "ChannelsManager",
            NodeKind::ColorSuppress => "ColorSuppress",
            NodeKind::Saturation => "Saturation",
            NodeKind::Blur => "Blur",
            NodeKind::Sharpen => "Sharpen",
            NodeKind::Glow => "Glow",
            NodeKind::Defocus => "Defocus",
            NodeKind::Erode => "Erode",
            NodeKind::IDistort => "IDistort",
            NodeKind::DirectionalBlur => "DirectionalBlur",
            NodeKind::Godray => "Godray",
            NodeKind::Soften => "Soften",
            NodeKind::GridWarp => "GridWarp",
            NodeKind::Deform => "Deform",
            NodeKind::HeatDistortion => "HeatDistortion",
            NodeKind::LensDistorsion => "LensDistorsion",
            NodeKind::STMap => "STMap",
            NodeKind::ContactSheet => "ContactSheet",
            NodeKind::Retime => "Retime",
            NodeKind::EdgeDetect => "EdgeDetect",
            NodeKind::DepthMap => "DepthMap",
            NodeKind::NormalMap => "NormalMap",
            NodeKind::Relight2D => "Relight2D",
            NodeKind::Degrain => "Degrain",
            NodeKind::Precomp => "Precomp",
            NodeKind::Normalize => "Normalize",
            NodeKind::LumaKey => "LumaKey",
            NodeKind::ChromaKey => "ChromaKey",
            NodeKind::DiffKey => "DiffKey",
            NodeKind::Speck => "Speck",
            NodeKind::SpeckColor => "SpeckColor",
            NodeKind::Cryptomatte => "Cryptomatte",
            NodeKind::Lightwrap => "Lightwrap",
            NodeKind::DrawMask => "DrawMask",
            NodeKind::Roto => "Roto",
            NodeKind::RotoBrush => "WizaM",
            NodeKind::Text => "Text",
            NodeKind::Viewer => "Viewer",
            NodeKind::Merge => "Merge",
            NodeKind::MultiMerge => "MultiMerge",
            NodeKind::KeyMix => "KeyMix",
            NodeKind::ZCompose => "ZCompose",
            NodeKind::DeepToFlat => "DeepToFlat",
            NodeKind::DeepFromFlat => "DeepFromFlat",
            NodeKind::DeepMerge => "DeepMerge",
            NodeKind::DeepCompress => "DeepCompress",
            NodeKind::DeepHoldout => "DeepHoldout",
            NodeKind::DeepTransform => "DeepTransform",
            NodeKind::DeepBlur => "DeepBlur",
            NodeKind::FrameHold => "FrameHold",
            NodeKind::Premult => "Premult",
            NodeKind::Unpremult => "Unpremult",
            NodeKind::Switch => "Switch",
            NodeKind::Transform
            | NodeKind::Move2D
            | NodeKind::Rotate
            | NodeKind::Scale => "Transform",
            NodeKind::CornerPin => "CornerPin",
            NodeKind::Crop => "Crop",
            NodeKind::Reformat => "Reformat",
            NodeKind::Tracking2D => "Tracking2D",
            NodeKind::PlanarTracker => "PlanarTracker",
            NodeKind::Custools => "Custools",
            NodeKind::Camera3D => "Camera3D",
            NodeKind::CameraTracker3D => "CameraTracker3D",
            NodeKind::Projector3D => "Projector3D",
            NodeKind::Light3D => "Light3D",
            NodeKind::Card3D => "Card3D",
            NodeKind::Scene3D => "Scene3D",
            NodeKind::Transform3D => "Transform3D",
            NodeKind::Model3D => "Model3D",
            NodeKind::Material3D => "Material3D",
            NodeKind::Text3D => "Text3D",
            NodeKind::Particle3D => "Particle3D",
            NodeKind::VdbIn => "VdbIn",
            NodeKind::ScanlineRender => "ScanlineRender",
            NodeKind::RaytraceRender => "RaytraceRender",
            NodeKind::Relight3D => "Relight3D",
            NodeKind::Ofx => "Ofx",
            NodeKind::Null => "Null",
            NodeKind::Backdrop => "Backdrop",
        }
    }

    /// Name shown in the shelf, node graph and inspector. Most tools use the
    /// compact class name; generators intentionally use descriptive labels.
    pub fn display_name(self) -> &'static str {
        match self {
            NodeKind::ChannelsManager => "Channels Manager",
            NodeKind::DepthMap => "Depth Map Generator",
            NodeKind::NormalMap => "Normal Map Generator",
            NodeKind::Camera3D => "3D Camera",
            NodeKind::CameraTracker3D => "3D Camera Tracker",
            NodeKind::Projector3D => "3D Projector",
            NodeKind::Light3D => "3D Light",
            NodeKind::Card3D => "3D Card",
            NodeKind::Scene3D => "3D Scene",
            NodeKind::Transform3D => "Transform 3D",
            NodeKind::Model3D => "3D Model",
            NodeKind::Material3D => "3D Material",
            NodeKind::Text3D => "3D Text",
            NodeKind::Particle3D => "3D Particles",
            NodeKind::VdbIn => "VDB Volume",
            NodeKind::RotoBrush => "WizaM",
            NodeKind::ScanlineRender => "Scanline Render",
            NodeKind::RaytraceRender => "Raytrace Render",
            NodeKind::Relight3D => "Relight 3D",
            other => other.class_name(),
        }
    }

    /// Short label for fixed-width tool tiles and Add Tool rows. The full
    /// [`display_name`](Self::display_name) remains available in tooltips.
    pub fn shelf_label(self) -> &'static str {
        match self {
            NodeKind::DepthMap => "Depth Map Gen",
            NodeKind::NormalMap => "Normal Map Gen",
            other => other.display_name(),
        }
    }

    pub fn category(self) -> Category {
        match self {
            NodeKind::FileIn
            | NodeKind::FileOut
            | NodeKind::Background
            | NodeKind::ColorWheel
            | NodeKind::Ramp
            | NodeKind::Noise
            | NodeKind::Checkerboard
            | NodeKind::DrawMask
            | NodeKind::Roto
            | NodeKind::Text
            | NodeKind::ContactSheet
            | NodeKind::Precomp
            | NodeKind::RotoBrush
            | NodeKind::Viewer => Category::Image,
            NodeKind::Add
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
            | NodeKind::Relight2D => Category::Color,
            NodeKind::Blur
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
            | NodeKind::HeatDistortion
            | NodeKind::LensDistorsion
            | NodeKind::EdgeDetect
            | NodeKind::DepthMap
            | NodeKind::NormalMap
            | NodeKind::FilmLook
            | NodeKind::Degrain
            | NodeKind::Normalize => Category::Filter,
            NodeKind::LumaKey
            | NodeKind::ChromaKey
            | NodeKind::DiffKey
            | NodeKind::Speck
            | NodeKind::SpeckColor
            | NodeKind::Cryptomatte
            | NodeKind::Lightwrap => Category::Key,
            NodeKind::Merge
            | NodeKind::MultiMerge
            | NodeKind::KeyMix
            | NodeKind::ZCompose
            | NodeKind::FrameHold
            | NodeKind::Premult
            | NodeKind::Unpremult
            | NodeKind::Switch => Category::Layer,
            NodeKind::DeepToFlat
            | NodeKind::DeepFromFlat
            | NodeKind::DeepMerge
            | NodeKind::DeepCompress
            | NodeKind::DeepHoldout
            | NodeKind::DeepTransform
            | NodeKind::DeepBlur => Category::Deep,
            NodeKind::Transform
            | NodeKind::Move2D
            | NodeKind::Rotate
            | NodeKind::Scale
            | NodeKind::CornerPin
            | NodeKind::Crop
            | NodeKind::Reformat
            | NodeKind::Tracking2D
            | NodeKind::PlanarTracker
            | NodeKind::STMap
            | NodeKind::Retime => Category::Transform,
            NodeKind::Camera3D
            | NodeKind::CameraTracker3D
            | NodeKind::Projector3D
            | NodeKind::Light3D
            | NodeKind::Card3D
            |             NodeKind::Scene3D
            | NodeKind::Transform3D
            | NodeKind::Model3D
            | NodeKind::Material3D
            | NodeKind::Text3D
            | NodeKind::Particle3D
            | NodeKind::VdbIn
            | NodeKind::ScanlineRender
            | NodeKind::RaytraceRender
            | NodeKind::Relight3D => Category::ThreeD,
            NodeKind::Ofx => Category::Ofx,
            NodeKind::Null => Category::Image,
            NodeKind::Custools | NodeKind::Backdrop => Category::Other,
        }
    }

    /// Short description, shown as a tooltip in the tool shelf.
    pub fn describe(self) -> &'static str {
        match self {
            NodeKind::FileIn => "Read a still, movie or full EXR channel set from disk",
            NodeKind::FileOut => "Write the result of the tree to disk",
            NodeKind::Background => "Solid colour field at project resolution",
            NodeKind::ColorWheel => "Generated hue wheel",
            NodeKind::Ramp => "Two-colour linear gradient",
            NodeKind::Noise => "Fractal value noise",
            NodeKind::Checkerboard => "Checker pattern for transforms",
            NodeKind::Add => "Add a constant colour",
            NodeKind::Brightness => "Gain and offset",
            NodeKind::ContrastLum => "Contrast around a luminance pivot",
            NodeKind::ContrastRGB => "Per-channel contrast",
            NodeKind::Gamma => "Power function",
            NodeKind::Invert => "Negative image",
            NodeKind::Fade => "Blend RGB toward a colour, preserving alpha",
            NodeKind::Expand => "Raise the black point",
            NodeKind::Compress => "Lower the white point",
            NodeKind::Clamp => "Clamp the signal range",
            NodeKind::AdjustHSV => "Offset hue, saturation, value",
            NodeKind::HueCurves => "Legacy HueCurves, migrated to AdjustHSV on load",
            NodeKind::ColorCorrect => "Lift, gamma and gain",
            NodeKind::ColorSpace => "Convert between transfer functions",
            NodeKind::ColorLookup => "Parametric black/mid/white lookup curve per channel",
            NodeKind::Grade => "RGB black point, white point and gamma colour grade",
            NodeKind::FilmLook => "Film grain, halation, bleach bypass, gate weave and .cube LUT",
            NodeKind::ChannelsManager => "Rearrange RGBA channels or select a whole EXR layer",
            NodeKind::ColorSuppress => "Suppress primary or secondary tints, or extract a matte",
            NodeKind::Saturation => "Scale saturation around a selectable luminance",
            NodeKind::Blur => "Separable gaussian blur",
            NodeKind::Sharpen => "Unsharp mask",
            NodeKind::Glow => "Blur the highlights and add them back",
            NodeKind::Defocus => "Soft blur focused by a Z buffer",
            NodeKind::Erode => "Shrink or grow bright mattes with a rectangular kernel",
            NodeKind::IDistort => "Warp an image with UV displacement values",
            NodeKind::DirectionalBlur => "Smear an image along a transform path",
            NodeKind::Godray => "Average scaled copies around a light centre",
            NodeKind::Soften => "Soften detail by reducing local Laplacian contrast",
            NodeKind::GridWarp => "Warp an image with an editable viewer grid",
            NodeKind::Deform => {
                "Four-tab deformer: Heat Distortion, IDistort, Wobble and Wave"
            }
            NodeKind::HeatDistortion => "Displace pixels with animated procedural noise",
            NodeKind::LensDistorsion =>
                "Add or remove Nuke-style radial and anamorphic lens distortion",
            NodeKind::STMap => "Remap an image with a normalized UV map",
            NodeKind::ContactSheet => "Tile clips or frame ranges into a contact sheet",
            NodeKind::Retime => "Change clip timing with speed and a warp curve",
            NodeKind::EdgeDetect => "Build a matte from image gradient magnitude",
            NodeKind::DepthMap => {
                "Generate a relative Z depth plate for ZCompose and Defocus from a still or movie frame"
            }
            NodeKind::NormalMap => {
                "Generate a tangent-space normal plate for relighting from a height source or depth pass"
            }
            NodeKind::Relight2D => {
                "Relight a beauty plate with a movable border light, normal map and depth pass"
            }
            NodeKind::Relight3D => {
                "Nuke-style relight using a 3D camera and Normal, Z and Position passes"
            }
            NodeKind::Degrain => {
                "Reduce noise with neighbouring-frame rejection and edge-aware spatial filtering"
            }
            NodeKind::Precomp => "Render a referenced .noda project or its pre-rendered frames",
            NodeKind::Normalize => {
                "Remap a Depth or scalar channel to 0 to 1 from its min and max"
            }
            NodeKind::LumaKey => "Matte from luminance",
            NodeKind::ChromaKey => "Matte from colour distance",
            NodeKind::DiffKey => "Matte from the difference of two inputs",
            NodeKind::Speck => "IBK-style clean-plate keyer with PIK controls, despill and masks",
            NodeKind::SpeckColor => "Build a PIKColor-style pseudo clean plate for Speck",
            NodeKind::Cryptomatte => "Generate a matte from EXR Cryptomatte object IDs",
            NodeKind::Lightwrap => "Wrap blurred background light around an alpha edge",
            NodeKind::DrawMask => "Draw a spline, rectangle or ellipse mask in the viewer",
            NodeKind::Roto => "Layered Natron-style rotoscoping shapes with feather and transform",
            NodeKind::RotoBrush => {
                "WizaM: extract a matte from foreground and background strokes with classical graph-cut segmentation"
            }
            NodeKind::Text => "Editable multiline text with font, alignment and styling",
            NodeKind::Viewer => "Lock the viewer to this input while editing other nodes",
            NodeKind::Merge => "Merge foreground over background",
            NodeKind::MultiMerge => {
                "Composite up to ten matted foregrounds in order over one background"
            }
            NodeKind::KeyMix => "Blend by a matte input",
            NodeKind::ZCompose => "Composite two layers by depth",
            NodeKind::DeepToFlat => "Flatten deep samples into a regular image",
            NodeKind::DeepFromFlat => "Build a one-sample deep image from a flat plate and Z depth",
            NodeKind::DeepMerge => "Depth-sorted merge of deep or flat images, with optional holdout",
            NodeKind::DeepCompress => "Limit samples per pixel while preserving coverage",
            NodeKind::DeepHoldout => "Cut deep samples behind a holdout surface or matte",
            NodeKind::DeepTransform => "Translate, rotate and scale deep samples with a Z offset",
            NodeKind::DeepBlur => "Depth-guarded separable blur of deep samples",
            NodeKind::FrameHold => "Hold one frame or a subsampled run of frames",
            NodeKind::Premult => "Multiply colour by alpha",
            NodeKind::Unpremult => "Divide colour by alpha",
            NodeKind::Switch => "Select one of any number of inputs at each frame",
            NodeKind::Transform => "Translate, rotate and scale around a centre",
            NodeKind::Move2D => "Legacy Move2D, migrated to Transform on load",
            NodeKind::Rotate => "Legacy Rotate, migrated to Transform on load",
            NodeKind::Scale => "Legacy Scale, migrated to Transform on load",
            NodeKind::CornerPin => "Four-corner perspective warp",
            NodeKind::Crop => "Cut the image to a rectangle and optionally reframe",
            NodeKind::Reformat => "Resize the image to a preset or custom format",
            NodeKind::Tracking2D => "Track 2D features and drive path, steady or affine motion",
            NodeKind::PlanarTracker => "Track a plane; keep the image unchanged or drive corner pin, steady or translation",
            NodeKind::Custools => "Reusable custom tool loaded from a .custools file",
            NodeKind::Camera3D => "Placed camera with a focal length and film back",
            NodeKind::CameraTracker3D => {
                "Solve a keyed 3D camera move from 2D tracker curves"
            }
            NodeKind::Projector3D => {
                "Projects an image through a 3D camera onto every object in the scene"
            }
            NodeKind::Light3D => "Point, direct, ambient, area or spot light in the 3D scene",
            NodeKind::Card3D => "Textured plane object placed in 3D space",
            NodeKind::Scene3D => "Gathers 3D planes, transforms and cameras into one scene",
            NodeKind::Transform3D => "Parent transform for the 3D geometry inside it",
            NodeKind::Model3D => "Import a GLB, glTF, OBJ, FBX or Alembic model with a 3D Material override",
            NodeKind::Material3D => "Reusable PBR material for 3D objects",
            NodeKind::Text3D => "Editable 3D text with size, spacing and extrusion",
            NodeKind::Particle3D => "Deterministic particle emitter with gravity and sprite shapes",
            NodeKind::VdbIn => "Read an OpenVDB volume sequence from disk",
            NodeKind::ScanlineRender => "Rasterise the 3D scene through a camera",
            NodeKind::RaytraceRender => "Path trace 3D models with WGSL compute and output an AOV",
            NodeKind::Ofx => "Run an installed OpenFX image-effect plugin",
            NodeKind::Null => "Pass an image through and bend the connection",
            NodeKind::Backdrop => "Frame that groups nodes with a label and colour",
        }
    }

    /// Inputs in slot order. Every node ends with a Mask slot; the preceding
    /// slots are image inputs.
    pub fn inputs(self) -> &'static [&'static str] {
        match self {
            // These have one image input and no mask slot. FileOut is a sink;
            // Null and Viewer pass the image through to their output.
            NodeKind::FileOut | NodeKind::Null => &["Input"],
            NodeKind::Backdrop => &[],
            // A camera plugs into a 3D Scene hub's CAM slot. Its optional IMG
            // plate is a viewing backdrop drawn in front of the lens; it is
            // not scene geometry, so there is still no mask slot.
            NodeKind::Camera3D => &["IMG"],
            // Tracks is a data socket carrying 2D tracker curves; CAM is the
            // camera whose lens defines the model and whose keys are rewritten.
            NodeKind::CameraTracker3D => &["Tracks", "CAM"],
            // 3D Projector is a camera with an image: the plate is projected
            // through its lens onto every object carried by the same 3D Scene.
            NodeKind::Projector3D => &["IMG"],
            NodeKind::Light3D => &[],
            // A 3D Material on this socket replaces the flat colour with a full
            // PBR description. It is a data socket, not an image buffer: the
            // material's own channels carry the plates.
            NodeKind::Text3D => &["Material"],
            // An optional plate supplies each particle's colour and alpha.
            NodeKind::Particle3D => &["IMG"],
            // A volume is scene data, like a light: it has no compositing
            // sockets and is found while walking a ScanlineRender's Scene input.
            NodeKind::VdbIn => &[],
            // IMG is deliberately blunt: this socket takes an image to place
            // on the plane, not a 3D Material description. 3D Model has the
            // data socket named Material.
            NodeKind::Card3D => &["IMG"],
            // Slot 0 is CAM; Object 1…N are appended at runtime. Two objects
            // are the base alongside the camera.
            NodeKind::Scene3D => &["CAM", "Object 1", "Object 2"],
            NodeKind::Transform3D => &["Input"],
            // A 3D Material is a data socket, not a second image buffer.
            NodeKind::Model3D => &["Material"],
            // HEIGHT is a data reference, not a compositing image input: the
            // renderer resolves it when building the displaced mesh. The four
            // PBR sockets work the same way, each one driving its own channel.
            NodeKind::Material3D => &["DISP", "COLOR", "METAL", "ROUGH", "A"],
            // A renderer consumes exactly one 3D Scene. The camera comes from
            // that scene's CAM socket, so there is no Camera or Mask socket.
            NodeKind::ScanlineRender | NodeKind::RaytraceRender => &["Scene"],
            NodeKind::Viewer => &["A", "B"],
            // Switch starts with two slots; more are appended at runtime.
            NodeKind::Switch => &["Input 0", "Input 1"],
            NodeKind::FileIn
            | NodeKind::Background
            | NodeKind::ColorWheel
            | NodeKind::Ramp
            | NodeKind::Noise
            | NodeKind::Checkerboard
            | NodeKind::Text => &["Mask"],
            NodeKind::DiffKey => &["A", "B", "Mask"],
            NodeKind::Speck => &["Fg", "PFg", "C", "Bg", "InM", "OutM", "Mask"],
            NodeKind::SpeckColor => &["Source", "InM", "Mask"],
            NodeKind::DrawMask => &["Mask"],
            // Roto gained a Source clip for RotoPaint-style brush, clone and
            // reveal strokes. Mask stays last so mask linking is unchanged.
            NodeKind::Roto => &["Source", "Mask"],
            // WizaM paints on this Source clip and emits a matte. Mask is
            // the standard downstream weighting input and stays last.
            NodeKind::RotoBrush => &["Source", "Mask"],
            NodeKind::Merge => &["Foreground", "Background", "Mask"],
            NodeKind::MultiMerge => &["Background", "FG0", "Mask0"],
            NodeKind::ChannelsManager => &["A", "B", "Mask"],
            NodeKind::KeyMix => &["A", "B", "Matte", "Mask"],
            NodeKind::IDistort => &["Input", "UV", "Mask"],
            // Natron puts the UV clip first and the sampled Source second.
            NodeKind::STMap => &["UV", "Source", "Mask"],
            // ContactSheet starts with one clip; connections append more.
            NodeKind::ContactSheet => &["Input 1"],
            NodeKind::Retime => &["Input", "Mask"],
            NodeKind::EdgeDetect => &["Input", "Mask"],
            NodeKind::Precomp => &[],
            NodeKind::Defocus => &["Input", "Z", "Mask"],
            NodeKind::Relight2D => &["Input", "Normal", "Z", "Mask"],
            // Camera accepts either a Camera3D or a Scene3D carrying a camera,
            // the way Nuke's Relight reads a camera from its 3D input.
            NodeKind::Relight3D => {
                &["Input", "Camera", "Normal", "Z", "Position", "Mask"]
            }
            NodeKind::Degrain => &["Input", "Mask"],
            NodeKind::Deform => &["Input", "UV", "Mask"],
            NodeKind::Normalize => &["Input", "Mask"],
            NodeKind::ZCompose | NodeKind::Lightwrap => {
                &["Foreground", "Background", "Mask"]
            }
            // Deep operators work on per-sample depth, so a 2D mask socket
            // would silently ignore deep samples. They deliberately have no mask.
            NodeKind::DeepToFlat
            | NodeKind::DeepFromFlat
            | NodeKind::DeepCompress
            | NodeKind::DeepTransform
            | NodeKind::DeepBlur => &["Input"],
            NodeKind::DeepMerge | NodeKind::DeepHoldout => &["A", "B"],
            NodeKind::Ofx => &["Source", "Mask"],
            _ => &["Input", "Mask"],
        }
    }

    pub fn image_input_count(self) -> usize {
        match self {
            // These have a single image input and deliberately no mask slot.
            NodeKind::FileOut | NodeKind::Null => 1,
            // Switch inputs are all image inputs; the count grows per node.
            // Viewer's two inputs are the A and B comparison buffers.
            NodeKind::Switch |             NodeKind::Viewer => self.inputs().len(),
            // 3D Camera's IMG socket is a viewing plate, not a compositing
            // input: the camera keeps its source classification below.
            NodeKind::Backdrop
            | NodeKind::Precomp
            | NodeKind::CameraTracker3D
            | NodeKind::Light3D
            | NodeKind::Material3D
            | NodeKind::Text3D
            | NodeKind::VdbIn => 0,
            NodeKind::Camera3D => 1,
            // The IMG socket of 3D Particles feeds every sprite's colour and alpha.
            NodeKind::Particle3D => 1,
            // Cards, scene hubs and 3D transforms carry geometry without a
            // matte, so the first socket is their image/geometry socket.
            NodeKind::Card3D
            | NodeKind::Projector3D
            | NodeKind::Scene3D
            | NodeKind::Transform3D => 1,
            NodeKind::Model3D => 0,
            // The single Scene input is a scene description, not a second
            // image buffer that could be reduced away by a mask.
            NodeKind::ScanlineRender | NodeKind::RaytraceRender => 1,
            // The Camera socket carries 3D data, not a second image buffer;
            // Input, Normal, Z and Position are the four image plates.
            NodeKind::Relight3D => 4,
            NodeKind::ContactSheet
            | NodeKind::DeepToFlat
            | NodeKind::DeepFromFlat
            | NodeKind::DeepMerge
            | NodeKind::DeepCompress
            | NodeKind::DeepHoldout
            | NodeKind::DeepTransform
            | NodeKind::DeepBlur => self.inputs().len(),
            _ => self.inputs().len() - 1,
        }
    }

    /// Input that receives a newly created upstream connection.
    ///
    /// Compositing nodes take the source on their Background socket so the
    /// Foreground stays free for the element being keyed or transformed. Every
    /// other operator uses its first image input. Source nodes have no image
    /// input and therefore no default slot.
    pub fn default_input_slot(self) -> Option<usize> {
        // 3D Model's Material socket is data, not an image, but it is still the
        // slot a newly created material should attach to.
        if self == NodeKind::Model3D {
            return Some(0);
        }
        // MultiMerge keeps BG at a fixed top slot; Mask and the FG list grow
        // after it without moving an existing background wire.
        if self == NodeKind::MultiMerge {
            return Some(MULTIMERGE_BG_SLOT);
        }
        // A 3D Camera is created as a camera, not spliced into an existing
        // image chain: its IMG plate is an optional viewing aid, and creating
        // one from a selected image used to leave the camera unconnected.
        if self == NodeKind::Camera3D {
            return None;
        }
        if self.image_input_count() == 0 {
            return None;
        }
        let labels = self.inputs();
        labels
            .iter()
            .position(|label| *label == "Background")
            .or(Some(0))
    }

    pub fn mask_slot(self) -> usize {
        match self {
            // MultiMerge's mattes are per-FG sockets, not a universal mask.
            NodeKind::MultiMerge
            | NodeKind::FileOut
            | NodeKind::Null
            | NodeKind::Viewer
            | NodeKind::Switch
            | NodeKind::ContactSheet
            | NodeKind::Precomp
            | NodeKind::Backdrop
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
            | NodeKind::DeepToFlat
            | NodeKind::DeepFromFlat
            | NodeKind::DeepMerge
            | NodeKind::DeepCompress
            | NodeKind::DeepHoldout
            | NodeKind::DeepTransform
            | NodeKind::DeepBlur => usize::MAX,
            _ => self.inputs().len() - 1,
        }
    }

    /// Nodes with a shader-backed GPU preview implementation. The CPU engine
    /// stays canonical for export, tracking, OFX and caching; this toggle only
    /// controls the transient viewer texture chain. Nodes not listed here keep
    /// using the CPU even when the global GPU preview is enabled.
    pub fn gpu_preview_toggle(self) -> bool {
        matches!(
            self,
            NodeKind::Add
                | NodeKind::Brightness
                | NodeKind::ContrastLum
                | NodeKind::ContrastRGB
                | NodeKind::Gamma
                | NodeKind::Invert
                | NodeKind::Fade
                | NodeKind::Expand
                | NodeKind::Compress
                | NodeKind::Clamp
                | NodeKind::ColorCorrect
                | NodeKind::ColorSpace
                | NodeKind::Merge
        )
    }

    /// Operators whose primary output is a matte. Dragging one of these onto
    /// another node in the graph connects straight to its Mask input.
    pub fn is_mask_source(self) -> bool {
        matches!(
            self,
            NodeKind::DrawMask
                | NodeKind::Roto
                | NodeKind::RotoBrush
                | NodeKind::Cryptomatte
                | NodeKind::LumaKey
                | NodeKind::ChromaKey
                | NodeKind::DiffKey
                | NodeKind::Speck
            )
    }

    pub fn is_source(self) -> bool {
        // A Backdrop has no image sockets at all; it is a graph annotation,
        // not an image generator that the renderer should evaluate. A Camera
        // 3D keeps its source classification even with an IMG plate wired in:
        // the renderer still evaluates it as a camera, not as a filter that
        // blends the plate into its background.
        self != NodeKind::Backdrop
            && (self.image_input_count() == 0 || self == NodeKind::Camera3D)
    }

    /// Whether a node uses the tall 150×96 image-source body with a rendered
    /// thumbnail. Camera, Model and 3D Material are data/scene nodes: they have
    /// no image input and no preview, so they use the compact body shared with
    /// Transform 3D and 3D Card instead. This is deliberately separate from
    /// `is_source()`, which the renderer still needs for image evaluation.
    pub fn shows_source_thumbnail(self) -> bool {
        self.is_source()
            && !matches!(
                self,
                NodeKind::Camera3D
                | NodeKind::CameraTracker3D
                | NodeKind::Projector3D
                | NodeKind::Light3D
                | NodeKind::Model3D
                | NodeKind::Material3D
                | NodeKind::Text3D
                | NodeKind::Particle3D
                | NodeKind::VdbIn
            )
    }

    pub fn is_output(self) -> bool {
        matches!(self, NodeKind::FileOut)
    }

    /// Whether this node can be routed into the Viewer window.
    ///
    /// FileOut is a render sink: it writes the frame it is given and has no
    /// image to inspect on its own, so it offers no Viewer action anywhere.
    pub fn can_send_to_viewer(self) -> bool {
        self != Self::FileOut
    }

    /// Whether the inspector should expose keyframe controls for this node.
    ///
    /// FileOut writes the frame it is given, FileIn reads one, and Viewer only
    /// displays one. None of them authors animation, so AutoKey, Key All,
    /// Clear Keys and per-parameter key squares only add noise there.
    pub fn supports_animation_controls(self) -> bool {
        !matches!(self, Self::FileOut | Self::FileIn | Self::Viewer)
    }

    /// Whether this node should offer a "Viewer" action in its inspector.
    /// FileOut is a sink and Viewer would only route to itself.
    pub fn offers_viewer_action(self) -> bool {
        self.can_send_to_viewer() && self != Self::Viewer
    }

    pub fn from_class(s: &str) -> Option<NodeKind> {
        // Script names are compact CamelCase. Accept the natural UI spellings
        // too ("Color Lookup", "Frame Hold", "Z compose", "Grade Node") by
        // removing separators and a trailing "Node".
        let compact: String = s
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
            .collect();
        let compact = compact
            .strip_suffix("node")
            .or_else(|| compact.strip_suffix("Node"))
            .unwrap_or(&compact);
        if compact.eq_ignore_ascii_case("drawmask") || compact.eq_ignore_ascii_case("draw mask") {
            return Some(NodeKind::Roto);
        }
        if compact.eq_ignore_ascii_case("wizam")
            || compact.eq_ignore_ascii_case("wizmask")
            || compact.eq_ignore_ascii_case("rotobrush")
            || compact.eq_ignore_ascii_case("rotomatte")
            || compact.eq_ignore_ascii_case("magicmask")
            || compact.eq_ignore_ascii_case("mattebrush")
        {
            return Some(NodeKind::RotoBrush);
        }
        // The three transform operators were merged into Transform. Old
        // scripts still create the combined node.
        if compact.eq_ignore_ascii_case("move2d")
            || compact.eq_ignore_ascii_case("rotate")
            || compact.eq_ignore_ascii_case("scale")
        {
            return Some(NodeKind::Transform);
        }
        if compact.eq_ignore_ascii_case("over") {
            return Some(NodeKind::Merge);
        }
        if compact.eq_ignore_ascii_case("huecurves")
            || compact.eq_ignore_ascii_case("hue curves")
        {
            return Some(NodeKind::AdjustHSV);
        }
        if compact.eq_ignore_ascii_case("godrays") {
            return Some(NodeKind::Godray);
        }
        if compact.eq_ignore_ascii_case("filmlook") {
            return Some(NodeKind::FilmLook);
        }
        if compact.eq_ignore_ascii_case("custools")
            || compact.eq_ignore_ascii_case("custool")
            || compact.eq_ignore_ascii_case("customtools")
            || compact.eq_ignore_ascii_case("customtool")
        {
            return Some(NodeKind::Custools);
        }
        // PIK is the Natron plugin that inspired Speck; accept it in scripts
        // so existing comps can be translated without renaming nodes.
        if compact.eq_ignore_ascii_case("pik")
            || compact.eq_ignore_ascii_case("specialkeyer")
        {
            return Some(NodeKind::Speck);
        }
        if compact.eq_ignore_ascii_case("pikcolor") {
            return Some(NodeKind::SpeckColor);
        }
        if compact.eq_ignore_ascii_case("dirblur") {
            return Some(NodeKind::DirectionalBlur);
        }
        if compact.eq_ignore_ascii_case("contactsheets")
            || compact.eq_ignore_ascii_case("contact sheet")
        {
            return Some(NodeKind::ContactSheet);
        }
        if compact.eq_ignore_ascii_case("precomp") || compact.eq_ignore_ascii_case("pre comp") {
            return Some(NodeKind::Precomp);
        }
        // Natron spells this "LensDistortion". Noda keeps the historical
        // "Distorsion" spelling used by its other distortion asset, but both
        // names must resolve to the same node.
        if compact.eq_ignore_ascii_case("lensdistortion") {
            return Some(NodeKind::LensDistorsion);
        }
        // The tool was previously called Shuffle. Keep that script spelling so
        // older scripts and pasted command lines still create the same node.
        if compact.eq_ignore_ascii_case("shuffle") {
            return Some(NodeKind::ChannelsManager);
        }
        // Script-friendly aliases for the two generator tools. "DepthAnything"
        // is the model family, accepted so pasted commands still create the node.
        if compact.eq_ignore_ascii_case("depthanything")
            || compact.eq_ignore_ascii_case("depthestimation")
            || compact.eq_ignore_ascii_case("depthmapgenerator")
            || compact.eq_ignore_ascii_case("depthgen")
        {
            return Some(NodeKind::DepthMap);
        }
        if compact.eq_ignore_ascii_case("normal")
            || compact.eq_ignore_ascii_case("bumpnormal")
            || compact.eq_ignore_ascii_case("normalmapgenerator")
            || compact.eq_ignore_ascii_case("normalgen")
        {
            return Some(NodeKind::NormalMap);
        }
        if compact.eq_ignore_ascii_case("relight3d")
            || compact.eq_ignore_ascii_case("3drelight")
        {
            return Some(NodeKind::Relight3D);
        }
        if compact.eq_ignore_ascii_case("relight2d")
            || compact.eq_ignore_ascii_case("relight")
            || compact.eq_ignore_ascii_case("relight2")
        {
            return Some(NodeKind::Relight2D);
        }
        if compact.eq_ignore_ascii_case("degrain") {
            return Some(NodeKind::Degrain);
        }
        // 3D vocabulary. "Axis" is Nuke's name for a parent transform and
        // "Card" is its name for a textured quad, so both are accepted.
        if compact.eq_ignore_ascii_case("camera")
            || compact.eq_ignore_ascii_case("cam")
            || compact.eq_ignore_ascii_case("3dcamera")
        {
            return Some(NodeKind::Camera3D);
        }
        if compact.eq_ignore_ascii_case("cameratracker3d")
            || compact.eq_ignore_ascii_case("3dcameratracker")
            || compact.eq_ignore_ascii_case("cameratracker")
            || compact.eq_ignore_ascii_case("camsolver")
            || compact.eq_ignore_ascii_case("camera solve")
            || compact.eq_ignore_ascii_case("track3d")
        {
            return Some(NodeKind::CameraTracker3D);
        }
        if compact.eq_ignore_ascii_case("projector3d")
            || compact.eq_ignore_ascii_case("projector")
            || compact.eq_ignore_ascii_case("3dprojector")
            || compact.eq_ignore_ascii_case("project")
        {
            return Some(NodeKind::Projector3D);
        }
        if compact.eq_ignore_ascii_case("light3d")
            || compact.eq_ignore_ascii_case("3dlight")
            || compact.eq_ignore_ascii_case("light")
            || compact.eq_ignore_ascii_case("pointlight")
            || compact.eq_ignore_ascii_case("directlight")
        {
            return Some(NodeKind::Light3D);
        }
        if compact.eq_ignore_ascii_case("card")
            || compact.eq_ignore_ascii_case("3dcard")
            || compact.eq_ignore_ascii_case("plane3d")
        {
            return Some(NodeKind::Card3D);
        }
        if compact.eq_ignore_ascii_case("text3d")
            || compact.eq_ignore_ascii_case("3dtext")
            || compact.eq_ignore_ascii_case("text 3d")
        {
            return Some(NodeKind::Text3D);
        }
        if compact.eq_ignore_ascii_case("particle3d")
            || compact.eq_ignore_ascii_case("3dparticles")
            || compact.eq_ignore_ascii_case("3dparticle")
            || compact.eq_ignore_ascii_case("particle")
        {
            return Some(NodeKind::Particle3D);
        }
        // Fusion calls its gather node a 3D merge; the Noda node is named
        // 3D Scene, but both spellings resolve to the same hub.
        if compact.eq_ignore_ascii_case("scene3d")
            || compact.eq_ignore_ascii_case("3dscene")
            || compact.eq_ignore_ascii_case("scene")
            || compact.eq_ignore_ascii_case("merge3d")
        {
            return Some(NodeKind::Scene3D);
        }
        if compact.eq_ignore_ascii_case("axis") || compact.eq_ignore_ascii_case("transform3") {
            return Some(NodeKind::Transform3D);
        }
        if compact.eq_ignore_ascii_case("model3d")
            || compact.eq_ignore_ascii_case("3dmodel")
            || compact.eq_ignore_ascii_case("model")
            || compact.eq_ignore_ascii_case("glb")
            || compact.eq_ignore_ascii_case("gltf")
            || compact.eq_ignore_ascii_case("fbx")
            || compact.eq_ignore_ascii_case("abc")
            || compact.eq_ignore_ascii_case("alembic")
        {
            return Some(NodeKind::Model3D);
        }
        if compact.eq_ignore_ascii_case("material3d")
            || compact.eq_ignore_ascii_case("3dmaterial")
            || compact.eq_ignore_ascii_case("material")
            || compact.eq_ignore_ascii_case("pbr")
        {
            return Some(NodeKind::Material3D);
        }
        if compact.eq_ignore_ascii_case("scanline")
            || compact.eq_ignore_ascii_case("render")
            || compact.eq_ignore_ascii_case("renderer")
            || compact.eq_ignore_ascii_case("scanlinerender3d")
        {
            return Some(NodeKind::ScanlineRender);
        }
        if compact.eq_ignore_ascii_case("raytrace")
            || compact.eq_ignore_ascii_case("raytracerender3d")
            || compact.eq_ignore_ascii_case("pathtrace")
        {
            return Some(NodeKind::RaytraceRender);
        }
        NodeKind::ALL
            .iter()
            .copied()
            .find(|k| k.class_name().eq_ignore_ascii_case(compact))
    }

    pub fn of_category(cat: Category) -> Vec<NodeKind> {
        NodeKind::ALL
            .iter()
            .copied()
            .filter(|k| k.category() == cat)
            .collect()
    }

    /// Whether the tool may be offered and created in this build. Disabled
    /// kinds remain in `ALL` so saved projects and their legacy aliases keep
    /// round-tripping; only new creation is blocked.
    pub fn is_creatable(self) -> bool {
        match self {
            NodeKind::CameraTracker3D => CAMERA_TRACKER_3D_ENABLED,
            NodeKind::Particle3D => PARTICLE_3D_ENABLED,
            NodeKind::VdbIn => VDB_ENABLED,
            NodeKind::RaytraceRender => RAYTRACE_RENDER_ENABLED,
            _ => true,
        }
    }

    /// True for nodes that understand `Image::deep` payloads. Any other
    /// operator working on a deep image drops its samples and uses the
    /// flattened pixels, which the renderer reports explicitly.
    pub fn is_deep_aware(self) -> bool {
        matches!(
            self,
            NodeKind::FileIn
                | NodeKind::FileOut
                | NodeKind::Null
                | NodeKind::Viewer
                | NodeKind::Switch
                | NodeKind::FrameHold
                | NodeKind::Precomp
                | NodeKind::ScanlineRender
                | NodeKind::DeepToFlat
                | NodeKind::DeepFromFlat
                | NodeKind::DeepMerge
                | NodeKind::DeepCompress
                | NodeKind::DeepHoldout
                | NodeKind::DeepTransform
                | NodeKind::DeepBlur
                | NodeKind::ZCompose
                | NodeKind::Defocus
        )
    }

    /// Shelf/menu listing with temporary distribution gates applied.
    pub fn creatable_of_category(cat: Category) -> Vec<NodeKind> {
        Self::of_category(cat)
            .into_iter()
            .filter(|k| k.is_creatable())
            .collect()
    }

    fn base_params(self) -> Vec<Param> {
        use NodeKind::*;
        match self {
            FileIn => vec![
                Param::text("path", "File", ""),
                Param::bool("premult", "Premultiply", true),
                Param::enumeration("space", "Input Space", 0, &["sRGB", "Linear"]),
                Param::bool("sequence", "Image Sequence", false).group("Sequence"),
                Param::int("seq_first", "First File", 1, i32::MIN / 4, i32::MAX / 4)
                    .group("Sequence"),
                Param::int("seq_last", "Last File", 1, i32::MIN / 4, i32::MAX / 4)
                    .group("Sequence"),
                Param::int("seq_step", "Frame Step", 1, 1, 1000).group("Sequence"),
                Param::int("seq_start", "Timeline Start", 0, i32::MIN / 4, i32::MAX / 4)
                    .group("Sequence"),
                Param::bool("proxy", "Build / Use Proxies", true).group("Proxy"),
                Param::enumeration(
                    "proxy_scale",
                    "Proxy Scale",
                    2,
                    crate::engine::file_proxy::PROXY_SCALE_OPTIONS,
                )
                .group("Proxy"),
                Param::text("proxy_folder", "Proxy Folder", "").group("Proxy"),
            ],
            FileOut => vec![
                Param::text("path", "File", "render/out.png"),
                Param::enumeration("format", "Format", 0, crate::engine::output::FORMAT_OPTIONS),
                Param::float("fps", "Frame Rate", 24.0, 1.0, 120.0),
            ],
            Background => vec![
                Param::color("color", "Colour", [0.02, 0.03, 0.06, 1.0]),
                Param::bool("match", "Use Project Format", true),
            ],
            ColorWheel => vec![
                Param::float("radius", "Radius", 0.42, 0.05, 1.0),
                Param::float("saturation", "Saturation", 0.9, 0.0, 1.0),
                Param::float("rotate", "Rotate", 0.0, -360.0, 360.0),
                Param::float("value", "Value", 1.0, 0.0, 4.0),
            ],
            Ramp => vec![
                Param::color("color_a", "Colour A", [0.02, 0.05, 0.10, 1.0]),
                Param::color("color_b", "Colour B", [0.10, 0.42, 0.52, 1.0]),
                Param::vec2("start", "Start", [0.0, 0.5]),
                Param::vec2("end", "End", [1.0, 0.5]),
            ],
            Noise => vec![
                Param::float("scale", "Scale", 6.0, 0.5, 512.0),
                Param::int("octaves", "Octaves", 4, 1, 8),
                Param::int("seed", "Seed", 7, 0, 9999),
                Param::bool("mono", "Monochrome", true),
            ],
            Checkerboard => vec![
                Param::color("color_a", "Colour A", [0.06, 0.06, 0.06, 1.0]),
                Param::color("color_b", "Colour B", [0.16, 0.16, 0.16, 1.0]),
                Param::float("size", "Cell Size", 48.0, 2.0, 512.0),
            ],
            Add => vec![Param::color("color", "Colour", [0.05, 0.05, 0.05, 0.0])],
            Brightness => vec![
                Param::float("gain", "Gain", 1.0, 0.0, 4.0),
                Param::float("offset", "Offset", 0.0, -1.0, 1.0),
            ],
            ContrastLum => vec![
                Param::float("contrast", "Contrast", 1.0, 0.0, 4.0),
                Param::float("pivot", "Pivot", 0.5, 0.0, 1.0),
            ],
            ContrastRGB => vec![Param::float("contrast", "Contrast", 1.0, 0.0, 4.0)],
            Gamma => vec![Param::float("gamma", "Gamma", 1.0, 0.05, 4.0)],
            Invert => vec![Param::float("amount", "Amount", 1.0, 0.0, 1.0)],
            Fade => vec![
                Param::float("amount", "Amount", 1.0, 0.0, 1.0),
                Param::color("color", "Fade To", [0.0, 0.0, 0.0, 0.0]),
            ],
            Expand => vec![Param::float("amount", "Amount", 0.0, 0.0, 1.0)],
            Compress => vec![Param::float("amount", "Amount", 0.0, 0.0, 1.0)],
            Clamp => vec![
                Param::float("low", "Low", 0.0, 0.0, 1.0),
                Param::float("high", "High", 1.0, 0.0, 4.0),
            ],
            AdjustHSV => vec![
                Param::float("hue", "Hue", 0.0, -180.0, 180.0),
                Param::float("sat", "Saturation", 0.0, -1.0, 1.0),
                Param::unbounded_float("val", "Value", 0.0),
            ],
            HueCurves => vec![
                // Legacy shape kept for old project deserialization; load
                // migration rewrites these into AdjustHSV's parameters.
                Param::float("hue", "Hue Rotate", 0.0, -180.0, 180.0),
                Param::float("sat", "Saturation", 1.0, 0.0, 4.0),
                Param::float("gain", "Gain", 1.0, 0.0, 4.0),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0),
            ],
            ColorCorrect => vec![
                Param::float("lift", "Lift", 0.0, -1.0, 1.0).group("Lift / Gamma / Gain"),
                Param::float("gamma", "Gamma", 1.0, 0.05, 4.0).group("Lift / Gamma / Gain"),
                Param::float("gain", "Gain", 1.0, 0.0, 4.0).group("Lift / Gamma / Gain"),
                Param::float("saturation", "Saturation", 1.0, 0.0, 4.0).group("Global"),
            ],
            ColorSpace => vec![
                Param::enumeration(
                    "mode",
                    "Convert",
                    0,
                    &[
                        "sRGB to Linear",
                        "Linear to sRGB",
                        "Log to Linear",
                        "Linear to Log",
                        "OCIO",
                    ],
                ),
                // Named spaces, not indices: a config can gain or lose colour
                // spaces without silently reinterpreting a saved comp.
                Param::text("source_space", "From", "ACEScg").group("OpenColorIO"),
                Param::text("dest_space", "To", "sRGB Encoded Rec.709 (sRGB)")
                    .group("OpenColorIO"),
            ],
            ColorLookup => {
                let identity = crate::engine::color_lookup::IDENTITY_JSON;
                vec![
                    Param::text("curve_master", "Master Curve", identity).group("Curves"),
                    Param::text("curve_red", "Red Curve", identity).group("Curves"),
                    Param::text("curve_green", "Green Curve", identity).group("Curves"),
                    Param::text("curve_blue", "Blue Curve", identity).group("Curves"),
                    Param::text("curve_alpha", "Alpha Curve", identity).group("Curves"),
                    Param::bool("channel_master", "Master", true).group("Channels"),
                    Param::bool("channel_r", "R", true).group("Channels"),
                    Param::bool("channel_g", "G", true).group("Channels"),
                    Param::bool("channel_b", "B", true).group("Channels"),
                    Param::bool("channel_a", "A", true).group("Channels"),
                    Param::float("range_min", "Range min", 0.0, -4.0, 4.0).group("Curve"),
                    Param::float("range_max", "Range max", 1.0, 0.01, 8.0).group("Curve"),
                    Param::enumeration(
                        "display",
                        "Display",
                        0,
                        &["Color Ramp", "RGB", "Luminance"],
                    )
                    .group("Curve"),
                    Param::enumeration(
                        "master_mode",
                        "Master Curve Mode",
                        0,
                        &["Standard", "Luminance"],
                    )
                    .group("Options"),
                    Param::enumeration(
                        "luma_math",
                        "Luminance Math",
                        0,
                        &["Rec. 709", "Rec. 601"],
                    )
                    .group("Options"),
                    Param::bool("clamp_black", "Clamp Black", false).group("Options"),
                    Param::bool("clamp_white", "Clamp White", false).group("Options"),
                    Param::bool("unpremult", "(Un)premultiply", true).group("Options"),
                    Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
                ]
            }
            Grade => vec![
                Param::linear_color(
                    "black_point",
                    "Black Point",
                    [0.0, 0.0, 0.0, 0.0],
                    0.0,
                    4.0,
                )
                .group("Range"),
                Param::linear_color(
                    "white_point",
                    "White Point",
                    [1.0, 1.0, 1.0, 1.0],
                    0.0,
                    4.0,
                )
                .group("Range"),
                Param::linear_color("lift", "Lift", [0.0, 0.0, 0.0, 0.0], -2.0, 4.0)
                    .group("Grade"),
                Param::linear_color("gain", "Gain", [1.0, 1.0, 1.0, 1.0], 0.0, 4.0)
                    .group("Grade"),
                Param::linear_color("multiply", "Multiply", [1.0, 1.0, 1.0, 1.0], 0.0, 4.0)
                    .group("Grade"),
                Param::linear_color("offset", "Offset", [0.0, 0.0, 0.0, 0.0], -2.0, 4.0)
                    .group("Grade"),
                Param::linear_color("gamma", "Gamma", [1.0, 1.0, 1.0, 1.0], 0.0, 4.0)
                    .group("Grade"),
                Param::bool("reverse", "Reverse", false).group("Options"),
                Param::bool("clamp_black", "Clamp Black", true).group("Options"),
                Param::bool("clamp_white", "Clamp White", false).group("Options"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            FilmLook => vec![
                Param::float("grain_amount", "RMS Granularity", 0.08, 0.0, 1.0).group("Grain"),
                Param::float("grain_size", "Radius (px)", 1.0, 0.0, 8.0).group("Grain"),
                Param::linear_color("grain_color", "Colour", [1.0, 1.0, 1.0, 1.0], 0.0, 4.0)
                    .group("Grain"),
                Param::int("grain_seed", "Seed", 7, 0, 100000).group("Grain"),
                Param::float("grain_tone_response", "Tone Response", 0.35, 0.0, 1.0)
                    .group("Grain"),
                Param::float("halation_amount", "Amount", 0.25, 0.0, 1.0).group("Halation"),
                Param::float("halation_size", "Size (px)", 12.0, 0.0, 64.0).group("Halation"),
                Param::float("halation_threshold", "Threshold", 0.65, 0.0, 1.0)
                    .group("Halation"),
                Param::linear_color(
                    "halation_color",
                    "Colour",
                    [1.0, 0.28, 0.12, 1.0],
                    0.0,
                    4.0,
                )
                .group("Halation"),
                Param::float("bleach", "Bleach Bypass", 0.0, 0.0, 1.0).group("Stock"),
                Param::float("gate_amount", "Gate Weave (px)", 0.0, 0.0, 20.0).group("Stock"),
                Param::float("gate_speed", "Weave Speed", 1.0, 0.0, 4.0).group("Stock"),
                Param::int("gate_seed", "Weave Seed", 3, 0, 100000).group("Stock"),
                Param::float("vignette_amount", "Amount", 0.25, 0.0, 1.0).group("Vignette"),
                Param::float("vignette_size", "Start", 0.55, 0.0, 1.0).group("Vignette"),
                Param::float("vignette_softness", "Softness", 0.35, 0.0, 1.0).group("Vignette"),
                Param::float("vignette_aspect", "Aspect", 1.0, 0.25, 4.0).group("Vignette"),
                Param::float("dust_amount", "Amount", 0.0, 0.0, 1.0).group("Dust & Hairs"),
                Param::float("dust_size", "Size (px)", 3.0, 1.0, 16.0).group("Dust & Hairs"),
                Param::int("dust_seed", "Seed", 11, 0, 100000).group("Dust & Hairs"),
                Param::linear_color("tint", "Tint", [1.0, 1.0, 1.0, 1.0], 0.0, 4.0)
                    .group("Colour"),
                Param::float("tint_strength", "Tint Strength", 0.0, 0.0, 1.0).group("Colour"),
                Param::bool("lut_enable", "Enable LUT", false).group("LUT"),
                Param::text("lut_file", "Cube File", "").group("LUT"),
                Param::float("lut_mix", "LUT Mix", 1.0, 0.0, 1.0).group("LUT"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            ChannelsManager => vec![
                Param::text(
                    "output_layer",
                    "Output Layer",
                    crate::engine::channels_manager::COLOR_LAYER,
                )
                .group("Output"),
                Param::enumeration(
                    "uv_mapping",
                    "UV Mapping",
                    0,
                    crate::engine::channels_manager::UV_MAPPING_OPTIONS,
                )
                .group("Output"),
                Param::text(
                    "channel_r",
                    "R",
                    crate::engine::channels_manager::DEFAULT_R,
                )
                .group("Channels"),
                Param::text(
                    "channel_g",
                    "G",
                    crate::engine::channels_manager::DEFAULT_G,
                )
                .group("Channels"),
                Param::text(
                    "channel_b",
                    "B",
                    crate::engine::channels_manager::DEFAULT_B,
                )
                .group("Channels"),
                Param::text(
                    "channel_a",
                    "A",
                    crate::engine::channels_manager::DEFAULT_A,
                )
                .group("Channels"),
                Param::bool("set_gba_from_r", "Set GBA From R", true).group("Channels"),
                Param::enumeration(
                    "components",
                    "Output Components",
                    0,
                    &["RGBA", "RGB", "Alpha"],
                )
                .group("Output"),
                Param::enumeration(
                    "alpha_state",
                    "Output Alpha State",
                    0,
                    crate::engine::ALPHA_STATE_OPTIONS,
                )
                .group("Output"),
            ],
            ColorSuppress => vec![
                Param::float("red_suppress", "Red Suppress", 0.0, 0.0, 1.0).group("Suppress"),
                Param::float("green_suppress", "Green Suppress", 0.0, 0.0, 1.0).group("Suppress"),
                Param::float("blue_suppress", "Blue Suppress", 0.0, 0.0, 1.0).group("Suppress"),
                Param::float("cyan_suppress", "Cyan Suppress", 0.0, 0.0, 1.0)
                    .group("Secondary"),
                Param::float("magenta_suppress", "Magenta Suppress", 0.0, 0.0, 1.0)
                    .group("Secondary"),
                Param::float("yellow_suppress", "Yellow Suppress", 0.0, 0.0, 1.0)
                    .group("Secondary"),
                Param::enumeration(
                    "output_mode",
                    "Output",
                    0,
                    &["Image", "Alpha", "Image and Alpha"],
                )
                .group("Output"),
                Param::bool("preserve_luma", "Preserve Luminance", false).group("Output"),
                Param::enumeration(
                    "luma_math",
                    "Luminance Math",
                    0,
                    crate::engine::LUMA_MATH_OPTIONS,
                )
                .group("Output"),
                Param::bool("unpremult", "Unpremultiply", false).group("Options"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            Saturation => vec![
                Param::float("saturation", "Saturation", 1.0, 0.0, 4.0).group("Colour"),
                Param::enumeration(
                    "luma_math",
                    "Luminance Math",
                    0,
                    crate::engine::LUMA_MATH_OPTIONS,
                )
                .group("Colour"),
                Param::bool("clamp_black", "Clamp Black", true).group("Range"),
                Param::bool("clamp_white", "Clamp White", false).group("Range"),
                Param::bool("unpremult", "Unpremultiply", false).group("Options"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            Blur => vec![
                Param::float("radius", "Amount", 8.0, 0.0, 200.0),
                Param::int("passes", "Passes", 3, 1, 5),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0),
            ],
            Sharpen => vec![
                Param::float("amount", "Amount", 0.6, 0.0, 4.0),
                Param::float("radius", "Radius", 2.0, 0.1, 40.0),
            ],
            Glow => vec![
                Param::float("threshold", "Threshold", 0.7, 0.0, 2.0),
                Param::float("radius", "Radius", 24.0, 0.0, 200.0),
                Param::float("gain", "Gain", 0.6, 0.0, 4.0),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0),
            ],
            Defocus => vec![
                Param::bool("use_z", "Use Z Buffer", true).group("Z"),
                Param::enumeration(
                    "depth",
                    "Depth From",
                    crate::engine::DEFOCUS_DEPTH_Z_PASS,
                    crate::engine::DEFOCUS_DEPTH_OPTIONS,
                )
                .group("Z"),
                Param::float("focus", "Focus Depth", 0.0, -1000.0, 1000.0).group("Z"),
                Param::float("range", "Focus Range", 1.0, 0.0, 1000.0).group("Z"),
                Param::bool("invert_z", "Far Is Front", false).group("Z"),
                Param::float("near_blur", "Near Blur", 1.0, 0.0, 1.0).group("Blur"),
                Param::float("far_blur", "Far Blur", 1.0, 0.0, 1.0).group("Blur"),
                Param::float("radius", "Max Radius", 18.0, 0.0, 200.0).group("Blur"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Blur"),
                Param::int("max_samples", "Max Samples", 64, 1, 1024).group("Deep"),
            ],
            Erode => vec![
                Param::int("size_x", "Size X", 1, 0, 100),
                Param::int("size_y", "Size Y", 1, 0, 100),
                Param::enumeration("mode", "Operation", 0, &["Erode", "Dilate"]),
                Param::int("iterations", "Iterations", 1, 1, 20),
                Param::enumeration(
                    "boundary",
                    "Boundary",
                    0,
                    &["Clamp", "Black"],
                ),
                Param::bool("unpremult", "Unpremultiply", false),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0),
            ],
            IDistort => vec![
                Param::enumeration(
                    "channel_u",
                    "U Channel",
                    0,
                    &["Red", "Green", "Blue", "Alpha", "0", "1"],
                )
                .group("Channels"),
                Param::enumeration(
                    "channel_v",
                    "V Channel",
                    1,
                    &["Red", "Green", "Blue", "Alpha", "0", "1"],
                )
                .group("Channels"),
                Param::enumeration(
                    "channel_a",
                    "Alpha Channel",
                    3,
                    &["Red", "Green", "Blue", "Alpha", "0", "1"],
                )
                .group("Channels"),
                Param::bool("unpremult_uv", "Unpremultiply UV", false).group("Channels"),
                Param::vec2("uv_offset", "UV Offset", [0.0, 0.0]).group("Mapping"),
                Param::vec2("uv_scale", "UV Scale", [1.0, 1.0]).group("Mapping"),
                Param::enumeration("filter", "Filter", 1, &["Nearest", "Bilinear"])
                    .group("Sampling"),
                Param::bool("clamp", "Clamp", false).group("Sampling"),
                Param::bool("black_outside", "Black Outside", false).group("Sampling"),
                Param::bool("unpremult", "Unpremultiply", false).group("Options"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            STMap => vec![
                Param::enumeration(
                    "channel_u",
                    "U Channel",
                    0,
                    &["Red", "Green", "Blue", "Alpha", "0", "1"],
                )
                .group("Channels"),
                Param::enumeration(
                    "channel_v",
                    "V Channel",
                    1,
                    &["Red", "Green", "Blue", "Alpha", "0", "1"],
                )
                .group("Channels"),
                Param::enumeration(
                    "channel_a",
                    "Alpha Channel",
                    3,
                    &["Red", "Green", "Blue", "Alpha", "0", "1"],
                )
                .group("Channels"),
                Param::bool("unpremult_uv", "Unpremultiply UV", false).group("Channels"),
                Param::vec2("uv_offset", "UV Offset", [0.0, 0.0]).group("Mapping"),
                Param::vec2("uv_scale", "UV Scale", [1.0, 1.0]).group("Mapping"),
                Param::enumeration(
                    "v_origin",
                    "V Origin",
                    0,
                    &["Bottom (Natron)", "Top (Noda)"],
                )
                .group("Mapping"),
                Param::enumeration("wrap_u", "Wrap U", 0, &["Clamp", "Repeat", "Mirror"])
                    .group("Mapping"),
                Param::enumeration("wrap_v", "Wrap V", 0, &["Clamp", "Repeat", "Mirror"])
                    .group("Mapping"),
                Param::enumeration("filter", "Filter", 1, &["Nearest", "Bilinear"])
                    .group("Sampling"),
                Param::bool("clamp", "Clamp Output", false).group("Sampling"),
                Param::bool("black_outside", "Black Outside", true).group("Sampling"),
                Param::bool("unpremult", "Unpremultiply", false).group("Options"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            ContactSheet => vec![
                {
                    let mut resolution =
                        Param::vec2("resolution", "Resolution", [3072.0, 2048.0]);
                    resolution.min = 16.0;
                    // A three-column AOV sheet with dozens of channels is
                    // legitimately taller than a 4K frame. Keep it editable.
                    resolution.max = 32768.0;
                    resolution.group("Grid")
                },
                {
                    let mut grid = Param::vec2("rows_columns", "Columns / Rows", [3.0, 4.0]);
                    grid.min = 1.0;
                    grid.max = 64.0;
                    grid.group("Grid")
                },
                Param::int("gap", "Gap", 0, 0, 256).group("Grid"),
                Param::bool("center", "Center in Cell", false).group("Grid"),
                Param::enumeration(
                    "row_order",
                    "Row Order",
                    0,
                    &["TopBottom", "BottomTop"],
                )
                .group("Grid"),
                Param::enumeration(
                    "col_order",
                    "Column Order",
                    0,
                    &["LeftRight", "RightLeft"],
                )
                .group("Grid"),
                Param::vec2("frame_range", "Frame Range", [0.0, 0.0]).group("Frames"),
                Param::bool("absolute", "Absolute Frame Range", false).group("Frames"),
                Param::bool("selection", "Enable Selection", false).group("Selection"),
                Param::int("selection_input", "Selection Input", 0, 0, 3).group("Selection"),
                Param::int("selection_frame", "Selection Frame", 0, -100000, 100000)
                    .group("Selection"),
            ],
            Retime => vec![
                Param::bool("reverse", "Reverse Input", false).group("Timing"),
                Param::float("speed", "Speed", 1.0, -100.0, 100.0).group("Timing"),
                Param::points("warp", "Warp Curve", retime_identity_warp()).group("Warp"),
                Param::enumeration("filter", "Filter", 2, &["None", "Nearest", "Linear"])
                    .group("Sampling"),
            ],
            EdgeDetect => vec![
                Param::enumeration(
                    "filter",
                    "Filter",
                    1,
                    &[
                        "Simple",
                        "Sobel",
                        "Rotation Invariant",
                        "Quasi-Gaussian",
                        "Gaussian",
                        "Box",
                        "Triangle",
                        "Quadratic",
                    ],
                )
                .group("Edge"),
                Param::enumeration(
                    "multi_channel",
                    "Multi-Channel",
                    3,
                    &["Separate", "RMS", "Max", "Tensor"],
                )
                .group("Edge"),
                Param::float("blur_size", "Blur Size", 0.0, 0.0, 64.0).group("Edge"),
                Param::float("erode_size", "Erode Size", 0.0, 0.0, 64.0).group("Edge"),
                Param::bool("nms", "Non-Maxima Suppression", false).group("Edge"),
                Param::bool("premult", "Unpremultiply", false).group("Options"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            DepthMap => vec![
                Param::enumeration(
                    "provider",
                    "Provider",
                    crate::engine::depth_map::DEPTH_PROVIDER_PROCEDURAL,
                    crate::engine::depth_map::DEPTH_PROVIDER_OPTIONS,
                )
                .group("Depth"),
                Param::enumeration(
                    "method",
                    "Method",
                    crate::engine::procedural_depth::METHOD_LANDSCAPE,
                    crate::engine::procedural_depth::PROCEDURAL_METHOD_OPTIONS,
                )
                .group("Depth"),
                Param::float("detail", "Detail", 0.5, 0.0, 1.0).group("Depth"),
                Param::bool("adjust_levels", "Adjust Map Levels", false).group("Matte"),
                Param::float("near_limit", "Near Limit", 0.2, 0.0, 0.95)
                    .group("Matte"),
                Param::float("gamma", "Gamma", 1.0, 0.1, 2.0).group("Matte"),
                Param::bool("postprocessing", "Postprocessing", false).group("Finesse"),
                Param::float("edge_blur", "Edge Blur", 0.75, 0.0, 16.0)
                    .group("Finesse"),
                Param::float("contract_expand", "Contract / Expand", 0.0, -1.0, 1.0)
                    .group("Finesse"),
                Param::text("model", "Model (.onnx)", "").group("Model"),
                Param::text("runtime", "ONNX Runtime", "").group("Model"),
                {
                    let mut size = Param::int("size", "Working Size (px)", 518, 14, 2048)
                        .group("Model");
                    size.step = 14.0;
                    size
                },
                Param::bool("cache", "Cache Frames", true).group("Model"),
                Param::bool("invert", "Invert Depth", true).group("Depth"),
                Param::bool("normalize", "Normalize Range", true).group("Depth"),
                Param::float("smooth", "Smooth (px)", 1.0, 0.0, 16.0).group("Depth"),
                Param::enumeration(
                    "output",
                    "Output",
                    0,
                    crate::engine::depth_map::DEPTH_OUTPUT_OPTIONS,
                )
                .group("Output"),
                Param::bool("write_z", "Write Z Channel", true).group("Output"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Output"),
            ],
            NormalMap => vec![
                Param::enumeration(
                    "method",
                    "Method",
                    0,
                    crate::engine::normal_map::NORMAL_METHOD_OPTIONS,
                )
                .group("Normal"),
                Param::enumeration(
                    "source",
                    "Height From",
                    0,
                    crate::engine::normal_map::NORMAL_SOURCE_OPTIONS,
                )
                .group("Normal"),
                stepped_float(
                    "normal_strength",
                    "Normal Strength",
                    1.5,
                    0.1,
                    3.0,
                    0.05,
                    "Normal",
                ),
                stepped_float("detail", "Detail Scale", 1.0, 0.5, 2.0, 0.1, "Normal"),
                stepped_float("blur", "Blur", 0.5, 0.0, 5.0, 0.5, "Height"),
                stepped_float("sharpen", "Sharpen", 0.0, 0.0, 2.0, 0.1, "Height"),
                stepped_float("black_level", "Black Level", 0.0, 0.0, 1.0, 0.01, "Levels"),
                stepped_float("white_level", "White Level", 1.0, 0.0, 1.0, 0.01, "Levels"),
                stepped_float("gamma", "Gamma", 1.0, 0.1, 3.0, 0.1, "Levels"),
                Param::bool("invert_height", "Invert Height", false).group("Height"),
                Param::enumeration(
                    "wrap",
                    "Edge Wrap",
                    0,
                    crate::engine::normal_map::NORMAL_WRAP_OPTIONS,
                )
                .group("Height"),
                Param::bool("invert_y", "Invert Y (DirectX)", false).group("Output"),
                Param::bool("write_height", "Write Height to Z", false).group("Output"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Output"),
            ],
            Relight2D => vec![
                stepped_float("light_x", "Light X", 1.0, 0.0, 1.0, 0.005, "Light"),
                stepped_float("light_y", "Light Y", 0.62, 0.0, 1.0, 0.005, "Light"),
                stepped_float("light_height", "Light Height", 0.55, 0.05, 3.0, 0.05, "Light"),
                Param::color(
                    "light_color",
                    "Light Colour",
                    [1.0, 0.88, 0.74, 1.0],
                )
                .group("Light"),
                stepped_float("diffuse", "Diffuse", 0.65, 0.0, 2.0, 0.05, "Light"),
                stepped_float("exposure", "Exposure (EV)", 0.5, -4.0, 4.0, 0.05, "Light"),
                stepped_float("specular", "Specular", 0.08, 0.0, 1.0, 0.01, "Light"),
                stepped_float("shininess", "Shininess", 24.0, 1.0, 128.0, 1.0, "Light"),
                Param::bool("invert_y", "Normal is DirectX", false).group("Normal"),
                stepped_float(
                    "normal_strength",
                    "Normal Strength",
                    1.0,
                    0.0,
                    2.0,
                    0.05,
                    "Normal",
                ),
                Param::enumeration(
                    "depth_source",
                    "Depth From",
                    crate::engine::DEPTH_SOURCE_Z_PASS,
                    crate::engine::DEPTH_SOURCE_OPTIONS,
                )
                .group("Depth"),
                stepped_float(
                    "depth_influence",
                    "Depth Influence",
                    0.35,
                    0.0,
                    1.0,
                    0.05,
                    "Depth",
                ),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Output"),
            ],
            Relight3D => vec![
                Param::text("camera_node", "Camera Node", "").group("Camera"),
                Param::bool("auto_camera", "Auto Camera", true).group("Camera"),
                Param::enumeration(
                    "normal_space",
                    "Normal Pass",
                    0,
                    crate::engine::relight3d::NORMAL_SPACE_OPTIONS,
                )
                .group("Passes"),
                Param::bool("invert_y", "Normal is DirectX", false).group("Passes"),
                stepped_float(
                    "normal_strength",
                    "Normal Strength",
                    1.0,
                    0.0,
                    2.0,
                    0.05,
                    "Passes",
                ),
                Param::enumeration(
                    "position_space",
                    "Position Pass",
                    0,
                    crate::engine::relight3d::POSITION_SPACE_OPTIONS,
                )
                .group("Passes"),
                Param::enumeration(
                    "depth_source",
                    "Depth From",
                    crate::engine::DEPTH_SOURCE_Z_PASS,
                    crate::engine::DEPTH_SOURCE_OPTIONS,
                )
                .group("Passes"),
                Param::enumeration(
                    "depth_space",
                    "Depth Units",
                    0,
                    crate::engine::relight3d::DEPTH_UNIT_OPTIONS,
                )
                .group("Passes"),
                Param::float("depth_far", "Depth Far", 10000.0, 0.001, 1_000_000.0)
                    .group("Passes"),
                Param::bool("light1_enable", "Light 1", true).group("Light 1"),
                Param::enumeration(
                    "light1_type",
                    "Type 1",
                    0,
                    crate::engine::relight3d::LIGHT_TYPE_OPTIONS,
                )
                .group("Light 1"),
                Param::float("light1_x", "X 1", 3.0, -100000.0, 100000.0).group("Light 1"),
                Param::float("light1_y", "Y 1", 2.0, -100000.0, 100000.0).group("Light 1"),
                Param::float("light1_z", "Z 1", 5.0, -100000.0, 100000.0).group("Light 1"),
                Param::float("light1_dx", "Dir X 1", 0.0, -1.0, 1.0).group("Light 1"),
                Param::float("light1_dy", "Dir Y 1", 0.0, -1.0, 1.0).group("Light 1"),
                Param::float("light1_dz", "Dir Z 1", -1.0, -1.0, 1.0).group("Light 1"),
                Param::color("light1_color", "Colour 1", [1.0, 0.95, 0.88, 1.0])
                    .group("Light 1"),
                Param::float("light1_intensity", "Intensity 1", 1.2, 0.0, 100.0)
                    .group("Light 1"),
                Param::float("light1_radius", "Falloff Radius 1", 10.0, 0.0, 100000.0)
                    .group("Light 1"),
                Param::bool("light2_enable", "Light 2", false).group("Light 2"),
                Param::enumeration(
                    "light2_type",
                    "Type 2",
                    0,
                    crate::engine::relight3d::LIGHT_TYPE_OPTIONS,
                )
                .group("Light 2"),
                Param::float("light2_x", "X 2", -4.0, -100000.0, 100000.0).group("Light 2"),
                Param::float("light2_y", "Y 2", 1.0, -100000.0, 100000.0).group("Light 2"),
                Param::float("light2_z", "Z 2", 3.0, -100000.0, 100000.0).group("Light 2"),
                Param::float("light2_dx", "Dir X 2", 0.0, -1.0, 1.0).group("Light 2"),
                Param::float("light2_dy", "Dir Y 2", 0.0, -1.0, 1.0).group("Light 2"),
                Param::float("light2_dz", "Dir Z 2", -1.0, -1.0, 1.0).group("Light 2"),
                Param::color("light2_color", "Colour 2", [0.55, 0.7, 1.0, 1.0])
                    .group("Light 2"),
                Param::float("light2_intensity", "Intensity 2", 0.8, 0.0, 100.0)
                    .group("Light 2"),
                Param::float("light2_radius", "Falloff Radius 2", 10.0, 0.0, 100000.0)
                    .group("Light 2"),
                Param::bool("light3_enable", "Light 3", false).group("Light 3"),
                Param::enumeration(
                    "light3_type",
                    "Type 3",
                    0,
                    crate::engine::relight3d::LIGHT_TYPE_OPTIONS,
                )
                .group("Light 3"),
                Param::float("light3_x", "X 3", 0.0, -100000.0, 100000.0).group("Light 3"),
                Param::float("light3_y", "Y 3", -3.0, -100000.0, 100000.0).group("Light 3"),
                Param::float("light3_z", "Z 3", 4.0, -100000.0, 100000.0).group("Light 3"),
                Param::float("light3_dx", "Dir X 3", 0.0, -1.0, 1.0).group("Light 3"),
                Param::float("light3_dy", "Dir Y 3", 0.0, -1.0, 1.0).group("Light 3"),
                Param::float("light3_dz", "Dir Z 3", -1.0, -1.0, 1.0).group("Light 3"),
                Param::color("light3_color", "Colour 3", [1.0, 0.4, 0.25, 1.0])
                    .group("Light 3"),
                Param::float("light3_intensity", "Intensity 3", 0.6, 0.0, 100.0)
                    .group("Light 3"),
                Param::float("light3_radius", "Falloff Radius 3", 10.0, 0.0, 100000.0)
                    .group("Light 3"),
                Param::bool("light4_enable", "Light 4", false).group("Light 4"),
                Param::enumeration(
                    "light4_type",
                    "Type 4",
                    0,
                    crate::engine::relight3d::LIGHT_TYPE_OPTIONS,
                )
                .group("Light 4"),
                Param::float("light4_x", "X 4", 0.0, -100000.0, 100000.0).group("Light 4"),
                Param::float("light4_y", "Y 4", 4.0, -100000.0, 100000.0).group("Light 4"),
                Param::float("light4_z", "Z 4", -2.0, -100000.0, 100000.0).group("Light 4"),
                Param::float("light4_dx", "Dir X 4", 0.0, -1.0, 1.0).group("Light 4"),
                Param::float("light4_dy", "Dir Y 4", 0.0, -1.0, 1.0).group("Light 4"),
                Param::float("light4_dz", "Dir Z 4", -1.0, -1.0, 1.0).group("Light 4"),
                Param::color("light4_color", "Colour 4", [0.9, 0.9, 1.0, 1.0])
                    .group("Light 4"),
                Param::float("light4_intensity", "Intensity 4", 0.5, 0.0, 100.0)
                    .group("Light 4"),
                Param::float("light4_radius", "Falloff Radius 4", 10.0, 0.0, 100000.0)
                    .group("Light 4"),
                Param::color("ambient", "Ambient", [0.02, 0.02, 0.025, 1.0]).group("Shading"),
                Param::bool("use_image_albedo", "Use Image as Albedo", true).group("Shading"),
                stepped_float("diffuse", "Diffuse", 1.0, 0.0, 4.0, 0.05, "Shading"),
                stepped_float("specular", "Specular", 0.3, 0.0, 4.0, 0.01, "Shading"),
                stepped_float("roughness", "Roughness", 0.25, 0.01, 1.0, 0.01, "Shading"),
                Param::enumeration(
                    "output_mode",
                    "Output",
                    0,
                    crate::engine::relight3d::OUTPUT_MODE_OPTIONS,
                )
                .group("Output"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Output"),
            ],
            Degrain => vec![
                Param::enumeration(
                    "method",
                    "Method",
                    0,
                    crate::engine::degrain::DEGRAIN_METHOD_OPTIONS,
                )
                .group("Method"),
                Param::int("temporal_frames", "Neighbour Frames", 1, 0, 3).group("Temporal"),
                stepped_float(
                    "temporal_amount",
                    "Temporal Amount",
                    0.70,
                    0.0,
                    1.0,
                    0.01,
                    "Temporal",
                ),
                stepped_float(
                    "motion_threshold",
                    "Motion Threshold",
                    0.08,
                    0.0,
                    1.0,
                    0.01,
                    "Temporal",
                ),
                stepped_float(
                    "spatial_amount",
                    "Spatial Amount",
                    0.35,
                    0.0,
                    1.0,
                    0.01,
                    "Spatial",
                ),
                stepped_float("spatial_radius", "Radius (px)", 1.0, 0.0, 8.0, 0.5, "Spatial"),
                stepped_float(
                    "edge_threshold",
                    "Edge Threshold",
                    0.12,
                    0.0,
                    1.0,
                    0.01,
                    "Spatial",
                ),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
                stepped_float("profile_gain", "Noise Profile Gain", 1.0, 0.0, 2.0, 0.01, "Profile"),
                stepped_float("chroma_amount", "Chroma Amount", 0.55, 0.0, 1.0, 0.01, "Spatial"),
                stepped_float("flicker_amount", "Flicker Reduction", 0.25, 0.0, 1.0, 0.01, "Temporal"),
                stepped_float("sharpen_amount", "Smart Sharpen", 0.0, 0.0, 0.5, 0.01, "Options"),
            ],
            Precomp => vec![
                Param::text("project", "Project File", "").group("Project"),
                Param::int("output_node", "Output Node", 0, 0, 100000).group("Project"),
                Param::text("write_node", "Write Node", "").group("Pre-render"),
                Param::bool("pre_render", "Pre-Render", true).group("Pre-render"),
                Param::text("sequence", "Rendered Sequence", "").group("Pre-render"),
                Param::int("first", "First Frame", 0, -100000, 100000).group("Pre-render"),
                Param::int("last", "Last Frame", 0, -100000, 100000).group("Pre-render"),
                Param::enumeration(
                    "on_error",
                    "On Error",
                    3,
                    &["Load previous", "Load next", "Load nearest", "Error", "Black"],
                )
                .group("Pre-render"),
            ],
            Normalize => vec![
                Param::enumeration(
                    "channel",
                    "Value From",
                    crate::engine::DEPTH_SOURCE_Z_PASS,
                    crate::engine::DEPTH_SOURCE_OPTIONS,
                )
                .group("Depth"),
                Param::float("range", "Range", 10000.0, 0.0, 1_000_000.0).group("Depth"),
            ],
            Custools => vec![
                Param::text("custools_file", "Custom Tool", "").group("Custom Tool"),
                Param::text("custools_name", "Tool Name", "").group("Custom Tool"),
                Param::text("custools_description", "Description", "").group("Custom Tool"),
            ],
            DirectionalBlur => vec![
                Param::vec2("translate", "Translate", [0.0, 0.0]).group("Transform"),
                Param::float("rotate", "Rotate", 0.0, -360.0, 360.0).group("Transform"),
                Param::vec2("scale", "Scale", [1.0, 1.0]).group("Transform"),
                Param::bool("uniform", "Uniform Scale", false).group("Transform"),
                Param::float("skew_x", "Skew X", 0.0, -4.0, 4.0).group("Transform"),
                Param::float("skew_y", "Skew Y", 0.0, -4.0, 4.0).group("Transform"),
                Param::enumeration("skew_order", "Skew Order", 0, &["XY", "YX"])
                    .group("Transform"),
                Param::float("amount", "Amount", 1.0, 0.0, 1.0).group("Blur"),
                Param::vec2("center", "Center", [0.5, 0.5]).group("Blur"),
                Param::bool("invert", "Invert", false).group("Blur"),
                Param::enumeration("filter", "Filter", 0, &["Box", "Triangle"]).group("Blur"),
                Param::int("samples", "Samples", 8, 1, 64).group("Blur"),
                Param::bool("centered", "Centered", false).group("Blur"),
                Param::float("fading", "Fading", 0.0, 0.0, 1.0).group("Blur"),
                Param::bool("clamp", "Clamp", false).group("Sampling"),
                Param::bool("black_outside", "Black Outside", false).group("Sampling"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            Godray => vec![
                Param::float("rotate", "Rotate", 0.0, -360.0, 360.0).group("Transform"),
                Param::vec2("scale", "Scale", [1.0, 1.0]).group("Transform"),
                Param::bool("uniform", "Uniform Scale", false).group("Transform"),
                Param::float("skew_x", "Skew X", 0.0, -4.0, 4.0).group("Transform"),
                Param::float("skew_y", "Skew Y", 0.0, -4.0, 4.0).group("Transform"),
                Param::enumeration("skew_order", "Skew Order", 0, &["XY", "YX"])
                    .group("Transform"),
                Param::float("amount", "Amount", 1.0, 0.0, 1.0).group("Rays"),
                Param::vec2("center", "Center", [0.5, 0.5]).group("Rays"),
                Param::bool("invert", "Invert", false).group("Rays"),
                Param::enumeration("filter", "Filter", 1, &["Nearest", "Bilinear"])
                    .group("Sampling"),
                Param::bool("clamp", "Clamp", false).group("Sampling"),
                Param::bool("black_outside", "Black Outside", false).group("Sampling"),
                Param::color("from_color", "From Color", [1.0, 1.0, 1.0, 1.0]).group("Colour"),
                Param::color("to_color", "To Color", [1.0, 1.0, 1.0, 1.0]).group("Colour"),
                Param::color("gamma", "Gamma", [1.0, 1.0, 1.0, 1.0]).group("Colour"),
                Param::int("steps", "Steps", 5, 0, 8).group("Rays"),
                Param::bool("max", "Max", false).group("Rays"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            Soften => vec![
                Param::float("amount", "Amount", 0.5, 0.0, 1.0),
                Param::vec2("size", "Size", [3.0, 3.0]),
                Param::bool("uniform", "Uniform Size", false),
                Param::enumeration(
                    "filter",
                    "Filter",
                    1,
                    &["Quasi-Gaussian", "Gaussian", "Box", "Triangle", "Quadratic"],
                ),
                Param::bool("unpremult", "Unpremultiply", false).group("Options"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            GridWarp => {
                vec![
                    Param::int("columns", "Columns", 7, 2, 16).group("Grid"),
                    Param::int("rows", "Rows", 4, 2, 16).group("Grid"),
                    Param::points("points", "Grid Points", grid_warp_points(7, 4)).group("Grid"),
                    Param::bool("clamp", "Clamp Source", true).group("Options"),
                    Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
                ]
            }
            Deform => vec![
                Param::enumeration(
                    "deformer",
                    "Deformer",
                    0,
                    crate::engine::deform::DEFORM_MODE_OPTIONS,
                )
                .group("Options"),
                Param::bool("clamp", "Clamp Source", true).group("Options"),
                Param::bool("black_outside", "Black Outside", false).group("Options"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
                Param::float("heat_amplitude", "Amplitude", 12.0, 0.0, 200.0).group("Heat"),
                stepped_float("heat_scale", "Scale", 80.0, 2.0, 512.0, 1.0, "Heat"),
                Param::int("heat_octaves", "Octaves", 3, 1, 6).group("Heat"),
                Param::int("heat_seed", "Seed", 7, 0, 9999).group("Heat"),
                stepped_float("heat_evolution", "Evolution", 0.08, -2.0, 2.0, 0.01, "Heat"),
                Param::enumeration(
                    "heat_direction",
                    "Direction",
                    1,
                    &["Omni", "Up", "Down", "Left", "Right"],
                )
                .group("Heat"),
                Param::enumeration(
                    "channel_u",
                    "U Channel",
                    0,
                    &["Red", "Green", "Blue", "Alpha", "0", "1"],
                )
                .group("IDistort"),
                Param::enumeration(
                    "channel_v",
                    "V Channel",
                    1,
                    &["Red", "Green", "Blue", "Alpha", "0", "1"],
                )
                .group("IDistort"),
                Param::enumeration(
                    "channel_a",
                    "Alpha Channel",
                    3,
                    &["Red", "Green", "Blue", "Alpha", "0", "1"],
                )
                .group("IDistort"),
                Param::bool("unpremult_uv", "Unpremultiply UV", false).group("IDistort"),
                Param::vec2("uv_offset", "UV Offset", [0.0, 0.0]).group("IDistort"),
                Param::vec2("uv_scale", "UV Scale", [1.0, 1.0]).group("IDistort"),
                Param::enumeration("filter", "Filter", 1, &["Nearest", "Bilinear"])
                    .group("IDistort"),
                Param::bool("unpremult", "Unpremultiply", false).group("IDistort"),
                stepped_float("jaggedness", "Jaggedness", 3.54, 0.0, 8.0, 0.01, "Wobble"),
                stepped_float("phase", "Phase", 0.0, 0.0, 1.0, 0.01, "Wobble"),
                stepped_float("x_scale", "X Scale", 1.0, 0.05, 8.0, 0.01, "Wobble"),
                stepped_float("y_scale", "Y Scale", 1.0, 0.05, 8.0, 0.01, "Wobble"),
                Param::int("random_seed", "Random Seed", 0, 0, 99999).group("Wobble"),
                stepped_float("wobble_strength", "Strength", 0.1, 0.0, 1.0, 0.01, "Wobble"),
                stepped_float("wobble_amount", "Wobble", 1.0, 0.0, 4.0, 0.01, "Wobble"),
                stepped_float("wobble_speed", "Speed", 1.0, -8.0, 8.0, 0.01, "Wobble"),
                stepped_float("wave_amplitude", "Amplitude", 8.0, 0.0, 200.0, 0.1, "Wave"),
                stepped_float("wave_cycles", "Cycles", 2.0, 0.1, 32.0, 0.1, "Wave"),
                stepped_float("wave_speed", "Speed", 0.5, -8.0, 8.0, 0.01, "Wave"),
                stepped_float("wave_phase", "Phase", 0.0, 0.0, 1.0, 0.01, "Wave"),
                Param::enumeration(
                    "wave_shape",
                    "Shape",
                    0,
                    crate::engine::deform::WAVE_SHAPE_OPTIONS,
                )
                .group("Wave"),
                Param::enumeration(
                    "wave_axis",
                    "Axis",
                    0,
                    crate::engine::deform::WAVE_AXIS_OPTIONS,
                )
                .group("Wave"),
                Param::vec2("wave_center", "Centre", [0.5, 0.5]).group("Wave"),
                stepped_float("wave_width", "Wavelength (px)", 80.0, 4.0, 1024.0, 1.0, "Wave"),
            ],
            HeatDistortion => vec![
                Param::float("amplitude", "Amplitude", 12.0, 0.0, 200.0),
                Param::float("scale", "Scale", 80.0, 2.0, 512.0),
                Param::int("octaves", "Octaves", 3, 1, 6),
                Param::int("seed", "Seed", 7, 0, 9999),
                Param::float("evolution", "Evolution", 0.08, -2.0, 2.0).group("Animation"),
                Param::enumeration(
                    "direction",
                    "Direction",
                    1,
                    &["Omni", "Up", "Down", "Left", "Right"],
                )
                .group("Animation"),
                Param::bool("clamp", "Clamp Source", true).group("Options"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            LensDistorsion => vec![
                Param::float("k1", "K1", 0.0, -2.0, 2.0).group("Lens"),
                Param::float("k2", "K2", 0.0, -2.0, 2.0).group("Lens"),
                lens_vec2_param("center", "Distortion Center", [0.0, 0.0], -1.0, 1.0, 0.01)
                    .group("Lens"),
                Param::float("squeeze", "Squeeze", 1.0, 0.1, 4.0).group("Lens"),
                lens_vec2_param(
                    "asymmetric",
                    "Asymmetric",
                    [0.0, 0.0],
                    -0.5,
                    0.5,
                    0.01,
                )
                .group("Lens"),
                Param::enumeration("direction", "Direction", 0, &["Distort", "Undistort"])
                    .group("Lens"),
                Param::enumeration("output_mode", "Output Mode", 0, &["Image", "STMap"])
                    .group("Lens"),
                Param::enumeration("filter", "Filter", 1, &["Nearest", "Bilinear"])
                    .group("Sampling"),
                Param::bool("black_outside", "Black Outside", false).group("Sampling"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Options"),
            ],
            LumaKey => vec![
                Param::float("low", "Low", 0.2, 0.0, 1.0),
                Param::float("high", "High", 0.6, 0.0, 1.0),
                Param::bool("invert", "Invert", false),
                Param::bool("premult", "Premultiply", true),
            ],
            ChromaKey => vec![
                Param::color("key", "Key Colour", [0.05, 0.45, 0.05, 1.0]),
                Param::float("tolerance", "Tolerance", 0.25, 0.0, 1.0),
                Param::float("softness", "Softness", 0.15, 0.0, 1.0),
                Param::float("spill", "Spill Suppress", 0.5, 0.0, 1.0),
            ],
            DiffKey => vec![
                Param::float("gain", "Gain", 4.0, 0.0, 20.0),
                Param::bool("invert", "Invert", false),
                Param::bool("premult", "Premultiply", true),
            ],
            Speck => vec![
                Param::enumeration("screenType", "Screen Type", 1, crate::engine::SPECK_SCREEN_OPTIONS)
                    .group("Key"),
                Param::color("color", "Screen Colour", [0.0, 0.0, 1.0, 1.0]).group("Key"),
                Param::bool("noKey", "No Key", false).group("Key"),
                Param::float("redWeight", "Red Weight", 0.5, 0.0, 2.0).group("Key"),
                Param::float("blueGreenWeight", "Blue/Green Weight", 0.5, 0.0, 2.0).group("Key"),
                Param::color("alphaBias", "Alpha Bias", [0.5, 0.5, 0.5, 1.0]).group("Key"),
                Param::color("despillBias", "Despill Bias", [0.5, 0.5, 0.5, 1.0])
                    .group("Despill"),
                Param::bool("despillBiasIsAlphaBias", "Use Alpha Bias for Despill", true)
                    .group("Despill"),
                Param::bool("ss", "Screen Subtraction", true).group("Despill"),
                Param::bool("clampAlpha", "Clamp", true).group("Screen Matte"),
                Param::float("screenClipMin", "Clip Black", 0.0, 0.0, 1.0).group("Screen Matte"),
                Param::float("screenClipMax", "Clip White", 1.0, 0.0, 1.0).group("Screen Matte"),
                Param::enumeration(
                    "screenReplace",
                    "Screen Replace",
                    3,
                    crate::engine::SPECK_REPLACE_OPTIONS,
                )
                .group("Replace"),
                Param::color("screenReplaceColor", "Screen Replace Colour", [0.5, 0.5, 0.5, 1.0])
                    .group("Replace"),
                Param::enumeration(
                    "sourceAlphaHandling",
                    "Source Alpha",
                    0,
                    crate::engine::SPECK_SOURCE_ALPHA_OPTIONS,
                )
                .group("Replace"),
                Param::enumeration(
                    "insideReplace",
                    "Inside Replace",
                    3,
                    crate::engine::SPECK_REPLACE_OPTIONS,
                )
                .group("Replace"),
                Param::color("insideReplaceColor", "Inside Replace Colour", [0.5, 0.5, 0.5, 1.0])
                    .group("Replace"),
                Param::bool("ubl", "Use Bg Luminance", false).group("Background"),
                Param::bool("ubc", "Use Bg Chroma", false).group("Background"),
                Param::enumeration(
                    "colorspace",
                    "Colorspace",
                    0,
                    crate::engine::SPECK_COLORSPACE_OPTIONS,
                )
                .group("Background"),
                Param::enumeration("show", "Output Mode", 9, crate::engine::SPECK_OUTPUT_OPTIONS)
                    .group("Output"),
            ],
            SpeckColor => {
                let mut darks = Param::color("off", "Darks", [0.0, 0.0, 0.0, 1.0]);
                darks.min = -1.0;
                darks.max = 1.0;
                let mut lights = Param::color("mult", "Lights", [1.0, 1.0, 1.0, 1.0]);
                lights.min = 0.0;
                lights.max = 2.0;
                vec![
                    Param::enumeration(
                        "screenType",
                        "Screen Type",
                        1,
                        crate::engine::SPECK_COLOR_SCREEN_OPTIONS,
                    )
                    .group("Plate"),
                    Param::float("size", "Size", 10.0, 0.0, 100.0).group("Plate"),
                    darks.group("Plate"),
                    lights.group("Plate"),
                    Param::float("erode", "Erode", 0.0, 0.0, 5.0).group("Refine"),
                    Param::float("multi", "Patch Black", 0.0, 0.0, 5.0).group("Refine"),
                    Param::bool("filt", "Filter", true).group("Refine"),
                    Param::float("level", "Level", 1.0, 0.0, 1.0).group("Output"),
                ]
            }
            Cryptomatte => vec![
                Param::text("path", "EXR Override", ""),
                Param::enumeration(
                    "view_mode",
                    "View Mode",
                    crate::engine::exr_io::CRYPTO_VIEW_COMBINED,
                    &["Combined", "Matte"],
                ),
                Param::text("set", "Set", ""),
                Param::text("objects", "Objects", ""),
                Param::float("gain", "Gain", 1.0, 0.0, 4.0),
                Param::float("threshold", "Threshold", 0.0, 0.0, 1.0),
                Param::bool("invert", "Invert", false),
            ],
            Lightwrap => vec![
                Param::float("size", "Wrap Size", 16.0, 0.0, 200.0),
                Param::float("spread", "Edge Spread", 6.0, 0.0, 100.0),
                Param::float("softness", "Softness", 8.0, 0.0, 100.0),
                Param::float("gain", "Background Gain", 1.0, 0.0, 4.0),
                Param::float("mix", "Mix", 0.5, 0.0, 1.0),
                Param::enumeration("mode", "Blend", 0, &["Add", "Screen"]),
            ],
            DrawMask => vec![
                Param::enumeration("shape", "Shape", 0, &["Spline", "Rectangle", "Ellipse"]),
                Param::float("softness", "Softness", 24.0, 0.0, 200.0),
                Param::bool("invert", "Invert", false),
                Param::points(
                    "points",
                    "Points",
                    vec![
                        MaskPoint::new([0.25, 0.25], 0.0),
                        MaskPoint::new([0.75, 0.25], 0.0),
                        MaskPoint::new([0.75, 0.75], 0.0),
                        MaskPoint::new([0.25, 0.75], 0.0),
                    ],
                ),
            ],
            Roto => vec![
                Param::enumeration(
                    "output_format",
                    "Format",
                    0,
                    crate::engine::roto::OUTPUT_FORMAT_OPTIONS,
                ),
                Param::int("output_width", "Width", 1920, 1, 16384).group("Format"),
                Param::int("output_height", "Height", 1080, 1, 16384).group("Format"),
                Param::text(
                    "shapes",
                    "Shapes",
                    &crate::engine::roto::default_shapes_json(),
                )
                .group("Items"),
                Param::text(
                    "layers",
                    "Layers",
                    &crate::engine::roto::default_layers_json(),
                )
                .group("Items"),
                Param::int("active", "Active Shape", 0, 0, 256).group("Items"),
                Param::enumeration(
                    "shape",
                    "Shape",
                    0,
                    crate::engine::roto::SHAPE_OPTIONS,
                )
                .group("Active Shape"),
                Param::bool("feather_enabled", "Enable Feather", false).group("Active Shape"),
                Param::float("softness", "Feather", 0.0, 0.0, 200.0).group("Active Shape"),
                Param::bool("invert", "Invert", false).group("Active Shape"),
                Param::points("points", "Points", Vec::new()).group("Active Shape"),
                Param::enumeration(
                    "output_components",
                    "Components",
                    0,
                    crate::engine::roto::OUTPUT_COMPONENTS_OPTIONS,
                )
                .group("Output"),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0).group("Output"),
                Param::int("motion_blur_samples", "Motion Blur", 1, 1, 16)
                    .group("Motion Blur"),
                Param::float("motion_blur_shutter", "Shutter", 0.0, 0.0, 2.0)
                    .group("Motion Blur"),
                Param::float("motion_blur_offset", "Shutter Offset", 0.0, -1.0, 1.0)
                    .group("Motion Blur"),
                Param::color("overlay_color", "Overlay Color", [0.35, 0.8, 1.0, 1.0])
                    .group("Viewer"),
                Param::enumeration(
                    "paint_tool",
                    "Paint Tool",
                    0,
                    crate::engine::roto::PAINT_TOOL_OPTIONS,
                )
                .group("Paint"),
                Param::float("brush_size", "Size", 28.0, 1.0, 400.0).group("Paint"),
                Param::float("brush_hardness", "Hardness", 0.5, 0.0, 1.0).group("Paint"),
                Param::float("brush_spacing", "Spacing", 0.15, 0.01, 1.0).group("Paint"),
                Param::float("brush_opacity", "Opacity", 1.0, 0.0, 1.0).group("Paint"),
                // 0 disables snapping; 1 places every stamp exactly on the
                // strongest luminance edge inside the search radius.
                Param::float("edge_snap", "Edge Snap", 0.0, 0.0, 1.0).group("Paint"),
                Param::bool("build_up", "Build Up", true).group("Paint"),
                Param::bool("pressure_opacity", "Pressure Opacity", false).group("Paint"),
                Param::bool("pressure_size", "Pressure Size", false).group("Paint"),
                Param::bool("pressure_hardness", "Pressure Hardness", false).group("Paint"),
                Param::int("clone_time_offset", "Time Offset", 0, -200, 200).group("Clone"),
                Param::vec2("clone_translate", "Translate", [0.0, 0.0]).group("Clone"),
                Param::float("clone_rotate", "Rotate", 0.0, -720.0, 720.0).group("Clone"),
                Param::vec2("clone_scale", "Scale", [1.0, 1.0]).group("Clone"),
                Param::vec2("clone_center", "Center", [0.5, 0.5]).group("Clone"),
                Param::enumeration(
                    "clone_filter",
                    "Filter",
                    0,
                    crate::engine::roto::CLONE_FILTER_OPTIONS,
                )
                .group("Clone"),
                Param::bool("black_outside", "Black Outside", false).group("Clone"),
                Param::bool("track_enable", "Track Paint", false).group("Planar Track"),
                Param::bool("track_auto", "Auto Tracker", false).group("Planar Track"),
                Param::text("track_node", "Tracker Node", "").group("Planar Track"),
            ],
            RotoBrush => vec![
                Param::enumeration("brush_mode", "Paint", 0, &["Foreground", "Background"])
                    .group("Brush"),
                Param::float("brush_size", "Size", 48.0, 1.0, 400.0).group("Brush"),
                Param::float("brush_hardness", "Hardness", 0.6, 0.0, 1.0).group("Brush"),
                Param::float("brush_spacing", "Spacing", 0.18, 0.02, 1.0).group("Brush"),
                // Serialised constraint stamps for every painted frame. The
                // dedicated inspector owns this field; the generic grid hides it.
                Param::text("brush_strokes", "Strokes", "").group("Data"),
                Param::int("iterations", "Iterations", 4, 1, 12).group("Segmentation"),
                Param::int("working_size", "Working Size", 384, 128, 768).group("Segmentation"),
                Param::float("fg_balance", "Foreground Balance", 1.0, 0.2, 4.0)
                    .group("Segmentation"),
                Param::float("detail_weight", "Edge Detail", 1.0, 0.0, 4.0).group("Segmentation"),
                Param::float("edge_feather", "Feather", 2.0, 0.0, 32.0).group("Matte"),
                Param::float("matte_gamma", "Matte Gamma", 1.0, 0.25, 4.0).group("Matte"),
                // V1 temporal reuse: warp the matte from `propagate_source`
                // into the current frame with block matching, then refine it.
                Param::bool("propagate", "Propagate", false).group("Temporal"),
                Param::int("propagate_source", "Source Frame", 0, -100000, 100000)
                    .group("Temporal"),
                Param::int("flow_search", "Search Radius", 24, 2, 80).group("Temporal"),
                Param::int("flow_block", "Block Size", 12, 4, 48).group("Temporal"),
                Param::int("flow_step", "Block Step", 4, 2, 16).group("Temporal"),
            ],
            Text => vec![
                Param::text("text", "Text", "Shot  ·  {tc}"),
                Param::enumeration(
                    "mode",
                    "Content",
                    0,
                    &["Custom", "Timecode", "Frames"],
                ),
                Param::int("frame_offset", "Frame Offset", 0, -10000, 10000),
                Param::int("tc_start", "TC Start", 0, 0, 100000),
                Param::text(
                    "font",
                    "Font",
                    crate::engine::fonts::DEFAULT_SELECTOR,
                ),
                Param::enumeration("align", "Align", 0, &["Left", "Center", "Right"]),
                Param::bool("bold", "Bold", false),
                Param::bool("underline", "Underline", false),
                Param::float("size", "Size", 72.0, 4.0, 400.0),
                Param::float("spacing", "Spacing", 0.0, -20.0, 100.0),
                Param::float("line_spacing", "Line Spacing", 0.0, -20.0, 100.0),
                Param::float("shear", "Shear", 0.0, -60.0, 60.0),
                Param::float("scale", "Scale", 1.0, 0.1, 4.0),
                Param::color("color", "Color", [1.0, 1.0, 1.0, 1.0]),
                Param::vec2("position", "Position", [0.08, 0.72]),
            ],
            Merge => vec![
                Param::float("opacity", "Opacity", 1.0, 0.0, 1.0),
                Param::enumeration("mode", "Blend", 0, MERGE_BLEND_OPTIONS),
            ],
            MultiMerge => {
                let mut params = Vec::new();
                for index in 0..MULTIMERGE_MAX_FOREGROUNDS {
                    let group = format!("FG{index}");
                    params.push(
                        Param::enumeration(
                            &multimerge_blend_key(index),
                            "Blend",
                            0,
                            MERGE_BLEND_OPTIONS,
                        )
                        .group(&group),
                    );
                    params.push(
                        Param::float(&multimerge_opacity_key(index), "Opacity", 1.0, 0.0, 1.0)
                            .group(&group),
                    );
                    params.push(
                        Param::enumeration(
                            &multimerge_mask_channel_key(index),
                            "Mask Channel",
                            0,
                            crate::engine::MASK_CHANNEL_OPTIONS,
                        )
                        .group(&group),
                    );
                    params.push(
                        Param::bool(&multimerge_mask_invert_key(index), "Invert Mask", false)
                            .group(&group),
                    );
                }
                params
            }
            KeyMix => vec![Param::float("mix", "Mix", 1.0, 0.0, 1.0)],
            ZCompose => vec![
                Param::enumeration(
                    "depth",
                    "Depth From",
                    0,
                    crate::engine::DEPTH_SOURCE_OPTIONS,
                ),
                Param::bool("reverse", "Far Is Front", false),
                Param::float("softness", "Softness", 0.0, 0.0, 1.0),
                Param::float("mix", "Mix", 1.0, 0.0, 1.0),
                Param::int("max_samples", "Max Samples", 64, 1, 1024),
            ],
            DeepToFlat => vec![],
            DeepFromFlat => vec![
                Param::float("default_z", "Default Z", 0.0, -10_000.0, 10_000.0),
                Param::int("max_samples", "Max Samples", 64, 1, 1024),
            ],
            DeepMerge => vec![
                Param::float("opacity", "Opacity", 1.0, 0.0, 1.0),
                Param::bool("holdout", "B Holds Out A", false),
                Param::bool("reverse", "Reverse Order", false),
                Param::int("max_samples", "Max Samples", 64, 1, 1024),
            ],
            DeepCompress => vec![
                Param::int("max_samples", "Max Samples", 64, 1, 1024),
                Param::enumeration(
                    "mode",
                    "Method",
                    0,
                    &["Merge Tail", "Nearest"],
                ),
            ],
            DeepHoldout => vec![Param::int("max_samples", "Max Samples", 64, 1, 1024)],
            DeepTransform => vec![
                Param::float("x", "Translate X", 0.0, -2000.0, 2000.0).group("Translate"),
                Param::float("y", "Translate Y", 0.0, -2000.0, 2000.0).group("Translate"),
                Param::float("scale_x", "Scale X", 1.0, 0.01, 8.0).group("Scale"),
                Param::float("scale_y", "Scale Y", 1.0, 0.01, 8.0).group("Scale"),
                Param::float("angle", "Rotate", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("center_x", "Centre X", 0.5, 0.0, 1.0).group("Pivot"),
                Param::float("center_y", "Centre Y", 0.5, 0.0, 1.0).group("Pivot"),
                Param::bool("wrap", "Wrap Edges", false).group("Options"),
                Param::float("z_offset", "Z Offset", 0.0, -10_000.0, 10_000.0).group("Depth"),
                Param::int("max_samples", "Max Samples", 64, 1, 1024).group("Depth"),
            ],
            DeepBlur => vec![
                Param::float("radius", "Amount", 8.0, 0.0, 200.0),
                Param::int("passes", "Passes", 3, 1, 5),
                Param::float("z_tolerance", "Depth Tolerance", 0.01, 0.0, 1000.0)
                    .group("Depth"),
                Param::int("max_samples", "Max Samples", 64, 1, 1024).group("Depth"),
            ],
            FrameHold => vec![
                Param::int("frame", "First Frame", 0, -100000, 100000),
                Param::int("increment", "Increment", 0, -100000, 100000),
            ],
            Premult => vec![
                Param::enumeration(
                    "channel",
                    "By",
                    0,
                    &["Alpha", "Red", "Green", "Blue", "None"],
                ),
                Param::bool("clamp", "Clamp", false),
            ],
            Unpremult => vec![
                Param::enumeration(
                    "channel",
                    "By",
                    0,
                    &["Alpha", "Red", "Green", "Blue", "None"],
                ),
                Param::bool("clamp", "Clamp", false),
            ],
            Switch => vec![Param::int("which", "Input", 0, 0, i32::MAX)],
            Transform => vec![
                Param::float("x", "Translate X", 0.0, -2000.0, 2000.0).group("Translate"),
                Param::float("y", "Translate Y", 0.0, -2000.0, 2000.0).group("Translate"),
                Param::float("scale_x", "Scale X", 1.0, 0.01, 8.0).group("Scale"),
                Param::float("scale_y", "Scale Y", 1.0, 0.01, 8.0).group("Scale"),
                Param::float("angle", "Rotate", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("center_x", "Centre X", 0.5, 0.0, 1.0).group("Pivot"),
                Param::float("center_y", "Centre Y", 0.5, 0.0, 1.0).group("Pivot"),
                Param::bool("wrap", "Wrap Edges", false).group("Options"),
                // Natron-style motion blur. Disabled by default so existing
                // comps and the deterministic self-test render stay identical.
                Param::bool("mb_enabled", "Enable", false).group("Motion Blur"),
                Param::float("mb_shutter", "Shutter", 0.5, 0.0, 2.0).group("Motion Blur"),
                Param::float("mb_offset", "Offset", 0.0, -1.0, 1.0).group("Motion Blur"),
                Param::int("mb_samples", "Samples", 8, 2, 32).group("Motion Blur"),
            ],
            Move2D => vec![
                Param::float("x", "X", 0.0, -2000.0, 2000.0),
                Param::float("y", "Y", 0.0, -2000.0, 2000.0),
                Param::float("scale_x", "X Scale", 1.0, 0.01, 8.0),
                Param::float("scale_y", "Y Scale", 1.0, 0.01, 8.0),
                Param::float("angle", "Angle", 0.0, -360.0, 360.0),
                Param::float("center_x", "Centre X", 0.5, 0.0, 1.0),
                Param::float("center_y", "Centre Y", 0.5, 0.0, 1.0),
                Param::bool("wrap", "Wrap Edges", false),
            ],
            Rotate => vec![
                Param::float("angle", "Angle", 0.0, -360.0, 360.0),
                Param::float("center_x", "Centre X", 0.5, 0.0, 1.0),
                Param::float("center_y", "Centre Y", 0.5, 0.0, 1.0),
            ],
            Scale => vec![
                Param::float("x", "X Scale", 1.0, 0.01, 4.0),
                Param::float("y", "Y Scale", 1.0, 0.01, 4.0),
                Param::float("center_x", "Centre X", 0.5, 0.0, 1.0),
                Param::float("center_y", "Centre Y", 0.5, 0.0, 1.0),
            ],
            CornerPin => vec![
                Param::vec2("tl", "Top Left", [0.0, 0.0]),
                Param::vec2("tr", "Top Right", [1.0, 0.0]),
                Param::vec2("br", "Bottom Right", [1.0, 1.0]),
                Param::vec2("bl", "Bottom Left", [0.0, 1.0]),
            ],
            Crop => vec![
                Param::float("left", "Left", 0.0, 0.0, 10000.0).group("Rectangle"),
                Param::float("top", "Top", 0.0, 0.0, 10000.0).group("Rectangle"),
                Param::float("right", "Right", 0.0, 0.0, 10000.0).group("Rectangle"),
                Param::float("bottom", "Bottom", 0.0, 0.0, 10000.0).group("Rectangle"),
                Param::float("softness", "Softness", 0.0, 0.0, 500.0).group("Rectangle"),
                Param::bool("reformat", "Reformat Output", false).group("Output"),
                Param::bool("black_outside", "Black Outside", true).group("Output"),
            ],
            Reformat => vec![
                Param::enumeration("preset", "Preset", 5, REFORMAT_PRESET_OPTIONS)
                    .group("Format"),
                Param::int("width", "Width", 1920, 1, 16384).group("Format"),
                Param::int("height", "Height", 1080, 1, 16384).group("Format"),
                Param::bool("force", "Force This Shape", false).group("Options"),
                Param::bool("center", "Center", true).group("Options"),
                Param::bool("black_outside", "Black Outside", true).group("Options"),
                // Type is deliberately last: presets and numeric fields define
                // the format first, then Type decides how the source is fitted.
                Param::enumeration("mode", "Type", 0, REFORMAT_TYPE_OPTIONS).group("Type"),
            ],
            Tracking2D => vec![
                Param::points(
                    "points",
                    "Tracks",
                    vec![MaskPoint::new([0.5, 0.5], 0.0)],
                ),
                Param::int(
                    "track",
                    "Active Track",
                    0,
                    0,
                    crate::engine::tracking::MAX_AUTO_TRACKS as i32 - 1,
                ),
                Param::int(
                    "auto_count",
                    "Auto Tracks",
                    20,
                    1,
                    crate::engine::tracking::MAX_AUTO_TRACKS as i32,
                )
                .group("Auto Track"),
                Param::float("auto_sep", "Auto Separation (px)", 24.0, 3.0, 512.0)
                    .group("Auto Track"),
                Param::int("reference", "Reference Frame", 1, -10000, 10000),
                // Natron's Tracker starts on "None": tracking alone never
                // moves the picture, and the output is chosen deliberately.
                // Defaulting to Path warped the whole frame the moment a
                // tracker was added, which looked like the plate moving
                // instead of the track.
                Param::enumeration(
                    "mode",
                    "Output",
                    crate::engine::tracking::motion::NONE,
                    crate::engine::tracking::TRACK2D_MODE_OPTIONS,
                ),
                pixel_size("pattern", "Pattern Size (px)", [21.0, 21.0], 3.0),
                pixel_size("search", "Search Area (px)", [71.0, 71.0], 5.0),
                Param::enumeration(
                    "score",
                    "Match Metric",
                    3,
                    crate::engine::tracking::TRACK2D_SCORE_OPTIONS,
                ),
                Param::float("pre_blur", "Pre-Blur", 0.9, 0.0, 10.0),
                Param::enumeration(
                    "ref_mode",
                    "Match Against",
                    0,
                    crate::engine::tracking::TRACK2D_REF_OPTIONS,
                ),
                // Prediction is on by default, as Natron's Kalman predictor
                // is: without it a pan faster than the search window loses the
                // feature on the first frame and never builds a velocity to
                // recover with.
                Param::float("predict", "Prediction", 1.0, 0.0, 1.0),
                Param::float("min_score", "Min Match", 0.75, 0.0, 0.95),
                // 0.05 rather than 0.08: smooth footage produces near-peaks
                // within 8 % of the winner, and holding on those cost more
                // tracks than the extra protection was worth.
                Param::float("margin", "Match Margin", 0.05, 0.0, 0.5),
                // Hold is the safe default: Adapt used to replace the reference
                // with a decoy and destroy the track for the rest of the shot.
                Param::enumeration(
                    "action",
                    "If Match Is Low",
                    0,
                    crate::engine::tracking::TRACK2D_ACTION_OPTIONS,
                ),
                Param::enumeration(
                    "model",
                    "Transform Model",
                    3,
                    crate::engine::tracking::TRACK2D_MODEL_OPTIONS,
                ),
                Param::int("jitter", "Jitter Period", 10, 0, 100),
            ],
            PlanarTracker => vec![
                Param::points(
                    "points",
                    "Corners",
                    vec![
                        MaskPoint::new([0.25, 0.25], 0.0),
                        MaskPoint::new([0.75, 0.25], 0.0),
                        MaskPoint::new([0.75, 0.75], 0.0),
                        MaskPoint::new([0.25, 0.75], 0.0),
                    ],
                ),
                Param::int("reference", "Reference Frame", 1, -10000, 10000),
                Param::enumeration(
                    "mode",
                    "Output",
                    crate::engine::tracking::planar_mode::TRACK_ONLY,
                    crate::engine::tracking::PLANAR_MODE_OPTIONS,
                ),
                pixel_size("pattern", "Patch Size (px)", [32.0, 32.0], 3.0),
                pixel_size("search", "Search Area (px)", [96.0, 96.0], 5.0),
                Param::int("grid", "Feature Grid", 5, 3, 9),
                Param::float("min_score", "Min Match", 0.55, 0.0, 0.95),
            ],
            Camera3D => vec![
                Param::float("translate_x", "Translate X", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_y", "Translate Y", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_z", "Translate Z", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("rotate_x", "Rotate X", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_y", "Rotate Y", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_z", "Rotate Z", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("scale", "Scale", 1.0, 0.001, 100.0).group("Scale"),
                Param::bool("lock_scale", "Lock Scale", false).group("Scale"),
                Param::float("focal", "Focal Length (mm)", 50.0, 1.0, 1000.0)
                    .group("Lens"),
                Param::float("aperture", "Film Back (mm)", 36.0, 1.0, 100.0).group("Lens"),
                Param::enumeration(
                    "projection",
                    "Projection",
                    0,
                    crate::engine::scene::PROJECTION_OPTIONS,
                )
                .group("Lens"),
                Param::float("ortho_height", "Ortho Height", 10.0, 0.001, 100000.0)
                    .group("Lens"),
                Param::unbounded_float("k1", "Radial K1", 0.0).group("Distortion"),
                Param::unbounded_float("k2", "Radial K2", 0.0).group("Distortion"),
                Param::unbounded_float("k3", "Radial K3", 0.0).group("Distortion"),
                Param::unbounded_float("p1", "Tangential P1", 0.0).group("Distortion"),
                Param::unbounded_float("p2", "Tangential P2", 0.0).group("Distortion"),
                Param::unbounded_float("cx", "Principal X", 0.5).group("Distortion"),
                Param::unbounded_float("cy", "Principal Y", 0.5).group("Distortion"),
                Param::float("near", "Near Clip", 0.1, 0.001, 1000.0).group("Clipping"),
                Param::float("far", "Far Clip", 10000.0, 1.0, 1000000.0).group("Clipping"),
                // A camera backdrop is a viewing aid, not a scene object: it
                // is drawn in front of the lens and never enters the scene
                // plan, so it cannot be picked or rendered by ScanlineRender.
                Param::bool("bg_enabled", "Show Background", false).group("Backdrop"),
                Param::text("bg_path", "Background Image", "").group("Backdrop"),
                Param::float("bg_opacity", "Background Opacity", 1.0, 0.0, 1.0)
                    .group("Backdrop"),
                Param::float("bg_distance", "Plate Distance", 10.0, 0.01, 100000.0)
                    .group("Backdrop"),
                Param::float("fbx_unit_scale", "FBX Unit Scale", 0.01, 0.0001, 1000.0)
                    .group("FBX Import"),
                Param::text("fbx_status", "FBX Status", "").group("FBX Import"),
            ],
            CameraTracker3D => vec![
                // The unified tracker owns its 2D point curve. Pattern and
                // search sizes are deliberately absent: the artist places
                // points and the engine chooses the correlation windows.
                Param::points(
                    "points",
                    "Tracks",
                    vec![MaskPoint::new([0.5, 0.5], 0.0)],
                )
                .group("Track"),
                Param::int(
                    "auto_count",
                    "Auto Tracks",
                    20,
                    1,
                    crate::engine::tracking::MAX_AUTO_TRACKS as i32,
                )
                .group("Track"),
                Param::float("auto_sep", "Auto Separation (px)", 24.0, 3.0, 512.0)
                    .group("Track"),
                Param::int("reference", "Reference Frame", 1, -10000, 10000).group("Track"),
                Param::bool("focal_known", "Focal Length Known", false).group("Camera Info"),
                Param::float("focal", "Focal Length (mm)", 50.0, 1.0, 1000.0)
                    .group("Camera Info"),
                Param::float("aperture", "Sensor Width (mm)", 36.0, 1.0, 100.0)
                    .group("Camera Info"),
                Param::unbounded_float("k1", "Radial K1", 0.0).group("Camera Info"),
                Param::unbounded_float("k2", "Radial K2", 0.0).group("Camera Info"),
                Param::unbounded_float("k3", "Radial K3", 0.0).group("Camera Info"),
                Param::unbounded_float("p1", "Tangential P1", 0.0).group("Camera Info"),
                Param::unbounded_float("p2", "Tangential P2", 0.0).group("Camera Info"),
                Param::unbounded_float("cx", "Principal X", 0.5).group("Camera Info"),
                Param::unbounded_float("cy", "Principal Y", 0.5).group("Camera Info"),
                Param::bool("filter_enabled", "Filter Tracks", false).group("Track Filter"),
                Param::int("filter_min_length", "Minimum Track Length", 6, 2, 1000)
                    .group("Track Filter"),
                // Compared against the solve's per-track residual, so the gate
                // has to sit near the Inlier Threshold (3 px by default). The
                // old 0.15 px default was unreachable on real footage: turning
                // the filter on rejected every track and left the solve with
                // nothing to bootstrap from.
                Param::float("filter_max_error", "Maximum Track Error (px)", 2.0, 0.0, 100.0)
                    .group("Track Filter"),
                Param::float(
                    "filter_max_solve_error",
                    "Maximum Solve Error (px)",
                    2.5,
                    0.0,
                    1000.0,
                )
                .group("Track Filter"),
                Param::text("track_exclusions", "Excluded Tracks", "[]").group("Track Filter"),
                Param::bool("use_project_range", "Use Project Range", true).group("Solve"),
                Param::int("range_start", "Start Frame", 1, -10000, 10000).group("Solve"),
                Param::int("range_end", "End Frame", 100, -10000, 10000).group("Solve"),
                Param::float("threshold_px", "Inlier Threshold (px)", 3.0, 0.1, 100.0)
                    .group("Solve"),
                Param::int("iterations", "RANSAC Samples", 64, 1, 512).group("Solve"),
                Param::int("refinement", "Refinement Passes", 6, 1, 50).group("Solve"),
                Param::int("min_tracks", "Minimum Shared Tracks", 8, 4, 512).group("Solve"),
                Param::bool("clear_keys", "Replace Camera Keys", true).group("Output"),
                Param::bool("write_translation", "Write Translation", true).group("Output"),
                Param::bool("write_rotation", "Write Rotation", true).group("Output"),
                Param::bool("smooth_keys", "Smooth Keys", true).group("Output"),
                Param::int("key_every", "Key Every N Frames", 1, 1, 60).group("Output"),
                Param::bool("fill_gaps", "Fill Gaps", true).group("Output"),
                Param::float("max_jump", "Max Jump (× median step)", 3.0, 0.0, 20.0)
                    .group("Output"),
                Param::text("survey_points", "Survey Points", "").group("Survey"),
                Param::text("ground_tracks", "Ground Tracks", "[]").group("Survey"),
                Param::float("ground_width", "Ground Width", 10.0, 0.1, 100000.0)
                    .group("Survey"),
                Param::float("ground_depth", "Ground Depth", 10.0, 0.1, 100000.0)
                    .group("Survey"),
                Param::text("ground_status", "Ground Status", "").group("Survey"),
                Param::text("solve_status", "Status", "Not solved yet").group("Report"),
                Param::int("solved_frames", "Solved Frames", 0, 0, i32::MAX / 4).group("Report"),
                Param::int("inliers", "Inliers", 0, 0, i32::MAX / 4).group("Report"),
                Param::int("rejected", "Rejected", 0, 0, i32::MAX / 4).group("Report"),
                Param::float("rms_error_px", "RMS Error (px)", 0.0, 0.0, 1e6).group("Report"),
                Param::float("focal_estimated", "Estimated Focal (mm)", 0.0, 0.0, 1e6)
                    .group("Report"),
                Param::text("focal_source", "Focal Source", "").group("Report"),
                Param::int("track_count", "Track Count", 0, 0, i32::MAX / 4).group("Report"),
                Param::int("filtered_tracks", "Filtered Tracks", 0, 0, i32::MAX / 4)
                    .group("Report"),
                Param::bool("survey_anchored", "Survey Anchored", false).group("Report"),
                Param::text("solve_overlay", "Reprojection Overlay", "").group("Report"),
                Param::text("solve_data", "Solve Export Data", "").group("Report"),
            ],
            // A projector is the same lens with a plate attached. Every camera
            // knob stays keyable; Opacity simply fades the projected plate over
            // the object's own surface.
            Projector3D => vec![
                Param::bool("enabled", "Enabled", true).group("Projection"),
                Param::float("translate_x", "Translate X", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_y", "Translate Y", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_z", "Translate Z", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("rotate_x", "Rotate X", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_y", "Rotate Y", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_z", "Rotate Z", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("scale", "Scale", 1.0, 0.001, 100.0).group("Scale"),
                Param::bool("lock_scale", "Lock Scale", false).group("Scale"),
                Param::float("focal", "Focal Length (mm)", 50.0, 1.0, 1000.0).group("Lens"),
                Param::float("aperture", "Film Back (mm)", 36.0, 1.0, 100.0).group("Lens"),
                Param::enumeration(
                    "projection",
                    "Projection",
                    0,
                    crate::engine::scene::PROJECTION_OPTIONS,
                )
                .group("Lens"),
                Param::float("ortho_height", "Ortho Height", 10.0, 0.001, 100000.0)
                    .group("Lens"),
                Param::float("near", "Near Clip", 0.1, 0.001, 1000.0).group("Clipping"),
                Param::float("far", "Far Clip", 10000.0, 1.0, 1000000.0).group("Clipping"),
                Param::float("opacity", "Opacity", 1.0, 0.0, 1.0).group("Projection"),
            ],
            Light3D => vec![
                Param::enumeration(
                    "light_type",
                    "Type",
                    0,
                    crate::engine::scene::LIGHT_TYPE_OPTIONS,
                )
                .group("Light"),
                Param::color("color", "Colour", [1.0, 1.0, 1.0, 1.0]).group("Light"),
                Param::float("intensity", "Intensity", 1.0, 0.0, 100.0).group("Light"),
                // Drawn inside the Intensity row rather than as a row of its
                // own: the inspector greys out that slider when this is set,
                // and leaves the number field live so a typed value cannot be
                // knocked back into the 1..5 travel by a stray drag.
                Param::bool("intensity_lock", "Lock Intensity", false).group("Light"),
                Param::float("range", "Range", 10.0, 0.001, 100000.0).group("Light"),
                Param::float("area_width", "Area Width", 2.0, 0.01, 1000.0).group("Area"),
                Param::float("area_height", "Area Height", 2.0, 0.01, 1000.0).group("Area"),
                Param::int("area_samples", "Area Samples", 4, 1, 16).group("Area"),
                Param::float("spot_angle", "Spot Angle", 35.0, 1.0, 89.0).group("Spot"),
                Param::float("spot_penumbra", "Spot Penumbra", 0.25, 0.0, 0.95).group("Spot"),
                Param::text("hdri_path", "HDRI File", "").group("HDRI"),
                Param::float("hdri_rotation", "HDRI Rotation", 0.0, -360.0, 360.0).group("HDRI"),
                Param::int("hdri_samples", "HDRI Samples", 16, 1, 256).group("HDRI"),
                Param::float("hdri_specular", "Specular", 1.0, 0.0, 4.0).group("HDRI"),
                Param::float("hdri_ao_strength", "AO Strength", 0.5, 0.0, 1.0).group("HDRI"),
                Param::int("hdri_ao_samples", "AO Samples", 8, 1, 16).group("HDRI"),
                Param::float("hdri_ao_radius", "AO Radius", 5.0, 0.01, 10000.0).group("HDRI"),
                Param::bool("cast_shadow", "Cast Shadow", false).group("Shadow"),
                Param::bool("self_shadow", "Self Shadow", true).group("Shadow"),
                Param::float("shadow_softness", "Shadow Softness", 0.0, 0.0, 10.0)
                    .group("Shadow"),
                Param::float("shadow_bias", "Shadow Bias", 0.01, 0.0, 1.0).group("Shadow"),
                Param::enumeration(
                    "link_mode",
                    "Light Linking",
                    0,
                    &["All", "Include", "Exclude"],
                )
                .group("Light Linking"),
                Param::text("link_objects", "Linked Objects", "").group("Light Linking"),
                Param::float("translate_x", "Translate X", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_y", "Translate Y", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_z", "Translate Z", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("rotate_x", "Rotate X", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_y", "Rotate Y", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_z", "Rotate Z", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("scale", "Scale", 1.0, 0.01, 100.0).group("Scale"),
                Param::bool("lock_scale", "Lock Scale", false).group("Scale"),
            ],
            Card3D => vec![
                Param::float("translate_x", "Translate X", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_y", "Translate Y", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_z", "Translate Z", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("rotate_x", "Rotate X", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_y", "Rotate Y", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_z", "Rotate Z", 0.0, -360.0, 360.0).group("Rotate"),
                // The card is a unit quad, so these are its width and height in
                // world units rather than a percentage. With Project Ratio on,
                // height is the controlling size and width follows the project
                // format, e.g. 16:9 for 1920x1080.
                Param::float("width", "Width", 1.0, 0.001, 10000.0).group("Size"),
                Param::float("height", "Height", 1.0, 0.001, 10000.0).group("Size"),
                Param::bool("project_ratio", "Project Ratio", true).group("Size"),
                Param::bool("lock_scale", "Lock Scale", false).group("Size"),
                Param::bool("uniform_scale", "Uniform Scale", false).group("Size"),
                Param::float("scale_z", "Scale Z", 1.0, 0.001, 10000.0).group("Size"),
                Param::int("subdiv_x", "Subdivisions X", 10, 1, 128).group("Mesh"),
                Param::int("subdiv_y", "Subdivisions Y", 10, 1, 128).group("Mesh"),
                // Blender-style Simple Deform Bend. The control mesh above is
                // what these knobs move; zero angle keeps the card flat.
                Param::float("bend_angle", "Bend Angle", 0.0, -360.0, 360.0).group("Bend"),
                Param::enumeration(
                    "bend_axis",
                    "Bend Axis",
                    0,
                    crate::engine::scene::BendAxis::OPTIONS,
                )
                .group("Bend"),
                Param::float("bend_origin", "Bend Origin", 0.0, -1.0, 1.0).group("Bend"),
                Param::float("opacity", "Opacity", 1.0, 0.0, 1.0).group("Options"),
                Param::bool("double_sided", "Double Sided", false).group("Options"),
            ],
            Scene3D => vec![
                // A hub normally sits at the top of a 3D branch. Turning this
                // off lets one scene be placed independently of a Transform
                // above it, the way a scene can be instanced into a rig.
                Param::bool("inherit", "Inherit Transform", true).group("Scene"),
            ],
            Transform3D => vec![
                Param::float("translate_x", "Translate X", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_y", "Translate Y", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_z", "Translate Z", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("rotate_x", "Rotate X", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_y", "Rotate Y", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_z", "Rotate Z", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("scale_x", "Scale X", 1.0, 0.001, 100.0).group("Scale"),
                Param::float("scale_y", "Scale Y", 1.0, 0.001, 100.0).group("Scale"),
                Param::float("scale_z", "Scale Z", 1.0, 0.001, 100.0).group("Scale"),
            ],
            Model3D => vec![
                Param::enumeration(
                    "primitive",
                    "Geometry",
                    0,
                    crate::engine::scene::PRIMITIVE_OPTIONS,
                )
                .group("Model"),
                Param::text("model_path", "Model (glb/gltf/obj/fbx/abc)", "").group("Model"),
                Param::float("primitive_size", "Size", 2.0, 0.001, 10000.0).group("Model"),
                Param::int("primitive_detail", "Detail", 16, 1, 128).group("Model"),
                Param::float("translate_x", "Translate X", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_y", "Translate Y", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_z", "Translate Z", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("rotate_x", "Rotate X", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_y", "Rotate Y", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_z", "Rotate Z", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("scale_x", "Scale X", 1.0, 0.001, 10000.0).group("Scale"),
                Param::float("scale_y", "Scale Y", 1.0, 0.001, 10000.0).group("Scale"),
                Param::float("scale_z", "Scale Z", 1.0, 0.001, 10000.0).group("Scale"),
                Param::bool("lock_scale", "Lock Scale", false).group("Scale"),
                Param::bool("uniform_scale", "Uniform Scale", false).group("Scale"),
                Param::bool("visible", "Visible", true).group("Model"),
            ],
            Material3D => vec![
                // The first family is PBR. Appending families here keeps the
                // same node usable for materials added later.
                Param::enumeration(
                    "material_type",
                    "Material Type",
                    0,
                    &["PBR", "Unlit", "Emission"],
                )
                .group("Material"),
                Param::color("base_color", "Base Colour", [1.0, 1.0, 1.0, 1.0])
                    .group("Surface"),
                Param::float("metallic", "Metallic", 0.0, 0.0, 1.0).group("Surface"),
                Param::float("roughness", "Roughness", 0.5, 0.0, 1.0).group("Surface"),
                Param::float("reflection", "Reflection", 1.0, 0.0, 1.0).group("Surface"),
                Param::float("alpha_cutoff", "Alpha Cutoff", 0.0, 0.0, 1.0).group("Surface"),
                Param::color("emissive", "Emissive", [0.0, 0.0, 0.0, 1.0])
                    .group("Emission"),
                // Height displacement is a material property: the HEIGHT
                // socket supplies the black/white plate, these knobs say how
                // far and from which grey level to move the mesh vertices.
                Param::float("displacement_scale", "Displacement Scale", 0.0, -100.0, 100.0)
                    .group("Displacement"),
                Param::float(
                    "displacement_midlevel",
                    "Displacement Midlevel",
                    0.5,
                    0.0,
                    1.0,
                )
                .group("Displacement"),
                Param::enumeration(
                    "displacement_direction",
                    "Displacement Direction",
                    0,
                    crate::engine::scene::DisplacementDirection::OPTIONS,
                )
                .group("Displacement"),
                Param::bool("double_sided", "Double Sided", false).group("Options"),
            ],
            Text3D => vec![
                Param::float("translate_x", "Translate X", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_y", "Translate Y", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_z", "Translate Z", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("rotate_x", "Rotate X", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_y", "Rotate Y", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("rotate_z", "Rotate Z", 0.0, -360.0, 360.0).group("Rotate"),
                Param::float("scale_x", "Scale X", 1.0, 0.001, 100.0).group("Scale"),
                Param::float("scale_y", "Scale Y", 1.0, 0.001, 100.0).group("Scale"),
                Param::float("scale_z", "Scale Z", 1.0, 0.001, 100.0).group("Scale"),
                Param::bool("lock_scale", "Lock Scale", false).group("Scale"),
                Param::text("body", "Text", "NODA").group("Text"),
                Param::text(
                    "font",
                    "Font",
                    crate::engine::fonts::DEFAULT_SELECTOR,
                )
                .group("Text"),
                Param::float("size", "Size", 1.0, 0.01, 1000.0).group("Text"),
                Param::int("resolution", "Resolution (px/unit)", 64, 8, 256).group("Text"),
                Param::enumeration(
                    TEXT_GEOMETRY_KEY,
                    "Geometry",
                    TEXT_GEOMETRY_MESH,
                    TEXT_GEOMETRY_OPTIONS,
                )
                .group("Geometry"),
                Param::float("extrude", "Extrude", 0.0, 0.0, 100.0).group("Geometry"),
                Param::float("bevel", "Bevel", 0.0, 0.0, 10.0).group("Geometry"),
                Param::int(
                    TEXT_BEVEL_RESOLUTION_KEY,
                    "Bevel Resolution",
                    TEXT_BEVEL_RESOLUTION_DEFAULT,
                    1,
                    16,
                )
                .group("Geometry"),
                Param::float("character_spacing", "Character Spacing", 0.0, -2.0, 10.0)
                    .group("Paragraph"),
                Param::float("line_spacing", "Line Spacing", 0.0, -2.0, 10.0)
                    .group("Paragraph"),
                Param::enumeration("align", "Align", 0, &["Left", "Center", "Right"])
                    .group("Paragraph"),
                Param::float("shear", "Shear", 0.0, -60.0, 60.0).group("Paragraph"),
                Param::bool("bold", "Bold", false).group("Style"),
                Param::bool("underline", "Underline", false).group("Style"),
                Param::color("color", "Colour", [1.0, 1.0, 1.0, 1.0]).group("Options"),
                Param::enumeration(
                    TEXT_SHADING_KEY,
                    "Shading",
                    TEXT_SHADING_UNLIT,
                    TEXT_SHADING_OPTIONS,
                )
                .group("Options"),
                Param::float("opacity", "Opacity", 1.0, 0.0, 1.0).group("Options"),
                Param::bool("double_sided", "Double Sided", true).group("Options"),
            ],
            VdbIn => vec![
                Param::text("path", "File", ""),
                Param::bool("sequence", "VDB Sequence", true).group("Sequence"),
                Param::int("seq_first", "First File", 0, i32::MIN / 4, i32::MAX / 4)
                    .group("Sequence"),
                Param::int("seq_last", "Last File", 199, i32::MIN / 4, i32::MAX / 4)
                    .group("Sequence"),
                Param::int("seq_step", "Frame Step", 1, 1, 1000).group("Sequence"),
                Param::int("seq_start", "Timeline Start", 0, i32::MIN / 4, i32::MAX / 4)
                    .group("Sequence"),
                Param::text("grids", "Grid Filter", "*").group("Volume"),
                Param::enumeration("vdb_placement", "Placement", 0,
                    &["Legacy frame centre", "Source origin", "Fitted reference"]).group("Volume"),
                Param::unbounded_float("vdb_pivot_x", "Reference X", 0.0).group("Volume"),
                Param::unbounded_float("vdb_pivot_y", "Reference Y", 0.0).group("Volume"),
                Param::unbounded_float("vdb_pivot_z", "Reference Z", 0.0).group("Volume"),
                Param::text("vdb_fit_reference", "Fit reference", "").group("Volume"),
                Param::bool("vdb_auto_fit", "Auto Fit on Import", true).group("Volume"),
                // Standard scene size used when no Cube Model3D is present.
                // A Cube overwrites it when one is used as the fit reference,
                // so the Cube can be deleted after the import.
                Param::float("vdb_fit_size", "Scene Reference Size", 2.0, 0.001, 10000.0)
                    .group("Volume"),
                Param::enumeration(
                    "coordinate_system",
                    "Coordinate System",
                    0,
                    &["Z-up (Blender)", "Y-up (Maya)"],
                )
                .group("Volume"),
                // Grid selectors are edited through the source-grid menus in
                // the VDB inspector; the keys stay in the schema so old comps
                // keep round-tripping.
                Param::text("density_grid", "Density Grid", "density").group("Volume"),
                Param::text("emission_grid", "Emission Grid", "flames").group("Volume"),
                Param::text("temperature_grid", "Temperature Grid", "temperature")
                    .group("Volume"),
                Param::text("red_grid", "Red Grid", "").group("Volume"),
                Param::text("green_grid", "Green Grid", "").group("Volume"),
                Param::text("blue_grid", "Blue Grid", "").group("Volume"),
                Param::enumeration("vdb_density_mode", "Density Normalization", 0,
                    &["Per-frame peak (legacy)", "Fixed reference", "Raw values"]).group("Smoke"),
                Param::unbounded_float("vdb_density_reference", "Reference Density Peak", 1.0).group("Smoke"),
                Param::float("density_scale", "Smoke Opacity", 55.0, 0.0, 5000.0)
                    .group("Smoke"),
                Param::float("density_threshold", "Cut Thin Wisps", 0.0, 0.0, 1000.0)
                    .group("Smoke"),
                Param::float("density_gamma", "Density Contrast", 1.0, 0.01, 4.0)
                    .group("Smoke"),
                Param::color("smoke_color", "Smoke Tint", [0.18, 0.20, 0.24, 1.0])
                    .group("Smoke"),
                Param::float("vdb_lighting", "Scene Light Response", 1.0, 0.0, 4.0)
                    .group("Lighting"),
                Param::float("vdb_self_shadow", "Self Shadow", 1.0, 0.0, 1.0)
                    .group("Lighting"),
                Param::float("vdb_anisotropy", "Anisotropy", 0.0, -0.9, 0.9)
                    .group("Lighting"),
                Param::float("vdb_multi_scatter", "Multi-Scatter", 0.0, 0.0, 1.0)
                    .group("Lighting"),
                Param::text("vdb_vector_grid", "Velocity Grid", "").group("Motion"),
                Param::float("vdb_velocity_streaks", "Velocity Streaks", 0.0, 0.0, 2.0)
                    .group("Motion"),
                Param::enumeration(
                    "emission_mode",
                    "Emission Mode",
                    0,
                    &["Heat", "Blackbody", "RGB Grids"],
                )
                .group("Fire"),
                Param::float("emission_gain", "Emission Gain", 2.0, 0.0, 20.0)
                    .group("Fire"),
                Param::float("fire_intensity", "Fire Intensity", 1.0, 0.0, 20.0)
                    .group("Fire"),
                Param::color("fire_color", "Fire Colour", [1.0, 0.42, 0.09, 1.0])
                    .group("Fire"),
                Param::float("temperature_scale", "Kelvin Scale", 1.0, 0.01, 100000.0)
                    .group("Fire"),
                Param::enumeration("vdb_solo", "Solo", 0, &["Off", "Smoke", "Fire", "Alpha"])
                    .group("Preview"),
                Param::enumeration("vdb_quality", "Sampling Quality", 0,
                    &["Manual", "Draft", "Final"]).group("Preview"),
                Param::int("volume_steps", "Ray Steps", 96, 8, 256).group("Preview"),
                Param::int("cache_frames", "Cached Frames", 3, 1, 16).group("Memory"),
                Param::float("translate_x", "Translate X", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_y", "Translate Y", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_z", "Translate Z", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("scale", "Scale", 1.0, 0.001, 100.0).group("Scale"),
                Param::bool("lock_scale", "Lock Scale", false).group("Scale"),
            ],
            Particle3D => vec![
                Param::float("translate_x", "Translate X", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_y", "Translate Y", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("translate_z", "Translate Z", 0.0, -10000.0, 10000.0)
                    .group("Translate"),
                Param::float("scale", "Scale", 1.0, 0.001, 100.0).group("Scale"),
                Param::bool("lock_scale", "Lock Scale", false).group("Scale"),
                Param::bool("face_camera", "Face Camera", true).group("Emitter"),
                Param::bool("random_rotation", "Random Rotation", false).group("Emitter"),
                Param::enumeration("blend", "Blend", 0, &["Add", "Over"]).group("Emitter"),
                Param::int("simulation_start", "Initial State", 0, 0, 100000)
                    .group("Emitter"),
                Param::enumeration("shape", "Emitter Shape", 1, &["Point", "Sphere", "Box"])
                    .group("Emitter"),
                Param::int("seed", "Random Seed", 7, 0, 9999).group("Emitter"),
                Param::int("max_particles", "Max Particles", 4096, 1, 65536).group("Emitter"),
                Param::float("birth_rate", "Birth Rate / s", 30.0, 0.0, 5000.0)
                    .group("Emitter"),
                Param::float("radius", "Sphere Radius", 0.5, 0.0, 1000.0).group("Emitter"),
                Param::float("width", "Box Width", 1.0, 0.0, 1000.0).group("Emitter"),
                Param::float("height", "Box Height", 1.0, 0.0, 1000.0).group("Emitter"),
                Param::float("depth", "Box Depth", 1.0, 0.0, 1000.0).group("Emitter"),
                Param::float("velocity_x", "Velocity X", 0.0, -1000.0, 1000.0).group("Physics"),
                Param::float("velocity_y", "Velocity Y", 1.0, -1000.0, 1000.0).group("Physics"),
                Param::float("velocity_z", "Velocity Z", 0.0, -1000.0, 1000.0).group("Physics"),
                Param::float("velocity_variance", "Velocity Variance", 0.2, 0.0, 1000.0)
                    .group("Physics"),
                Param::float("gravity_x", "Gravity X", 0.0, -1000.0, 1000.0).group("Physics"),
                Param::float("gravity_y", "Gravity Y", -1.8, -1000.0, 1000.0)
                    .group("Physics"),
                Param::float("gravity_z", "Gravity Z", 0.0, -1000.0, 1000.0).group("Physics"),
                Param::float("drag", "Drag", 0.1, 0.0, 100.0).group("Physics"),
                Param::float("turbulence", "Turbulence", 0.0, -100.0, 100.0).group("Physics"),
                Param::float("noise_scale", "Noise Scale", 1.0, 0.01, 100.0).group("Physics"),
                Param::float("noise_speed", "Noise Speed", 1.0, -100.0, 100.0).group("Physics"),
                Param::float("life_min", "Life Min", 1.0, 0.01, 60.0).group("Lifetime"),
                Param::float("life_max", "Life Max", 3.0, 0.01, 60.0).group("Lifetime"),
                Param::float("size_start", "Size Start", 0.12, 0.0, 100.0).group("Lifetime"),
                Param::float("size_end", "Size End", 0.0, 0.0, 100.0).group("Lifetime"),
                Param::float("opacity_start", "Opacity Start", 1.0, 0.0, 1.0).group("Lifetime"),
                Param::float("opacity_end", "Opacity End", 0.0, 0.0, 1.0).group("Lifetime"),
                Param::float("curve_exponent", "Curve Exponent", 1.0, 0.01, 10.0)
                    .group("Lifetime"),
                Param::float("spin", "Spin", 0.0, -100.0, 100.0).group("Lifetime"),
                Param::float("motion_blur", "Motion Blur", 0.0, 0.0, 4.0).group("Motion"),
                Param::color("colour_start", "Start Colour", [1.0, 0.8, 0.3, 1.0])
                    .group("Colour"),
                Param::color("colour_end", "End Colour", [0.8, 0.1, 0.05, 0.0])
                    .group("Colour"),
            ],
            ScanlineRender => vec![
                Param::int("samples", "Anti-aliasing", 2, 1, 8).group("Sampling"),
                Param::enumeration("backend", "Backend", 0, &["CPU", "GPU (experimental)"])
                    .group("Options"),
                Param::color("background", "Background", [0.0, 0.0, 0.0, 0.0])
                    .group("Options"),
                Param::bool("deep_samples", "Emit Deep Samples", false).group("Deep"),
                Param::int("max_samples", "Max Samples", 64, 1, 1024).group("Deep"),
            ],
            RaytraceRender => vec![
                Param::int("samples", "Samples", 16, 1, 256).group("Sampling"),
                Param::enumeration(
                    "sequence",
                    "Sampler",
                    2,
                    &["PCG", "Halton", "Sobol"],
                )
                .group("Sampling"),
                Param::int("tile", "Tile Size", 64, 16, 1024).group("Sampling"),
                Param::enumeration(
                    "aov",
                    "Output",
                    0,
                    &["Beauty", "Albedo", "Normal", "Depth", "Position", "ObjectID"],
                )
                .group("Output"),
            ],
            Ofx => vec![Param::text("plugin", "OFX Plugin", "")],
            Viewer => vec![
                Param::int("slot", "Viewer Slot", 1, 1, 9),
                Param::bool("compare", "Compare A/B", false),
                Param::float("wipe", "Wipe Position", 0.5, 0.0, 1.0),
            ],
            Null => Vec::new(),
            Backdrop => vec![
                Param::text("label", "Label", "Backdrop"),
                Param::color("color", "Colour", [0.16, 0.21, 0.27, 1.0]),
                Param::float("width", "Width", 360.0, 120.0, 4000.0),
                Param::float("height", "Height", 220.0, 100.0, 4000.0),
            ],
        }
    }

    /// Every node gets the same final strength control. The renderer blends
    /// between the node's unmodified input and its result with this value, so
    /// 1 is the full operation and 0 leaves the composition untouched.
    pub fn default_params(self) -> Vec<Param> {
        let mut params = self.base_params();
        if self.mask_slot() != usize::MAX {
            params.push(Param::enumeration(
                "mask_channel",
                "Mask Channel",
                0,
                crate::engine::MASK_CHANNEL_OPTIONS,
            ));
            params.push(Param::bool("mask_invert", "Invert Mask", false));
            params.push(Param::enumeration(
                "mask_combine",
                "Mask Combine",
                0,
                crate::engine::MASK_COMBINE_OPTIONS,
            ));
        }
        // FileOut is a sink and Viewer is a comparison display: neither has
        // an image to blend against, so the universal Strength is meaningless.
        // The 3D tools are geometry rather than pixel operators, and a render's
        // Scene input describes a scene instead of being an image to blend
        // against, so Strength does not apply to them either.
        if !self.is_output()
            && self != NodeKind::Viewer
            && self != NodeKind::Backdrop
            && self != NodeKind::Camera3D
            && self != NodeKind::CameraTracker3D
            && self != NodeKind::Projector3D
            && self != NodeKind::Light3D
            && self != NodeKind::Card3D
            && self != NodeKind::Scene3D
            && self != NodeKind::Transform3D
            && self != NodeKind::Model3D
            && self != NodeKind::Material3D
            && self != NodeKind::Text3D
            && self != NodeKind::Particle3D
            && self != NodeKind::VdbIn
            && self != NodeKind::ScanlineRender
            && self != NodeKind::RaytraceRender
            && !matches!(
                self,
                NodeKind::DeepToFlat
                    | NodeKind::DeepFromFlat
                    | NodeKind::DeepMerge
                    | NodeKind::DeepCompress
                    | NodeKind::DeepHoldout
                    | NodeKind::DeepTransform
                    | NodeKind::DeepBlur
            )
        {
            params.push(Param::float("strength", "Strength", 1.0, 0.0, 1.0));
        }
        if self.gpu_preview_toggle() {
            params.push(
                Param::bool("gpu", "Accelerate Preview", true).group("Performance"),
            );
        }
        params
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Value;

    #[test]
    fn ofx_node_has_source_and_mask_slots() {
        let kind = NodeKind::Ofx;
        assert_eq!(kind.category(), Category::Ofx);
        assert_eq!(kind.inputs(), &["Source", "Mask"]);
        assert_eq!(kind.image_input_count(), 1);
        assert_eq!(kind.mask_slot(), 1);
        assert_eq!(kind.default_params()[0].key, "plugin");
        assert!(NodeKind::from_class("ofx").is_some());
    }

    #[test]
    fn three_d_tools_get_their_own_category() {
        assert_eq!(Category::ThreeD.name(), "3D");
        assert_eq!(Category::ThreeD.hotkey(), "D");
        assert_eq!(Category::ALL.len(), 10);
        // The 3D tools are the only ones in the category, and all fifteen of
        // them are in it, so the shelf tab and the Add menu are both populated.
        let mut kinds = NodeKind::of_category(Category::ThreeD);
        kinds.sort_by_key(|k| k.class_name());
        assert_eq!(
            kinds,
            vec![
                NodeKind::Camera3D,
                NodeKind::CameraTracker3D,
                NodeKind::Card3D,
                NodeKind::Light3D,
                NodeKind::Material3D,
                NodeKind::Model3D,
                NodeKind::Particle3D,
                NodeKind::Projector3D,
                NodeKind::RaytraceRender,
                NodeKind::Relight3D,
                NodeKind::ScanlineRender,
                NodeKind::Scene3D,
                NodeKind::Text3D,
                NodeKind::Transform3D,
                NodeKind::VdbIn,
            ]
        );
        // Category tints must be distinct so the graph reads at a glance.
        let mut seen = Vec::new();
        for cat in Category::ALL {
            assert!(!seen.contains(&cat.rgb()), "duplicate tint for {}", cat.name());
            seen.push(cat.rgb());
        }
    }

    #[test]
    fn text3d_is_a_compact_scene_object_with_text_controls() {
        let kind = NodeKind::Text3D;
        assert_eq!(kind.class_name(), "Text3D");
        assert_eq!(kind.display_name(), "3D Text");
        assert_eq!(kind.category(), Category::ThreeD);
        // One data socket: a 3D Material that replaces the flat colour. It is
        // not an image input, so it has no mask slot and no thumbnail.
        assert_eq!(kind.inputs(), &["Material"] as &[&str]);
        assert_eq!(kind.image_input_count(), 0);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert!(!kind.shows_source_thumbnail());
        let params = kind.default_params();
        for key in ["body", "font", "size", "extrude", "bevel", "align", "geometry", "shading"] {
            assert!(params.iter().any(|p| p.key == key), "missing {key}");
        }
        // New nodes build real glyph triangles; Legacy exists only so projects
        // written before the mesh path keep their plate stack.
        let geometry = params.iter().find(|p| p.key == TEXT_GEOMETRY_KEY).unwrap();
        assert_eq!(geometry.value.as_i32(), TEXT_GEOMETRY_MESH as i32);
        assert_eq!(geometry.options, vec!["Mesh", "Legacy"]);
        assert!(!params.iter().any(|p| p.key == "strength"));
        assert_eq!(
            params.iter().find(|p| p.key == "font").unwrap().value.as_text(),
            crate::engine::fonts::DEFAULT_SELECTOR
        );
        assert!(NodeKind::from_class("text3d").is_some());
    }

    #[test]
    fn particle3d_exposes_a_deterministic_emitter() {
        let kind = NodeKind::Particle3D;
        assert_eq!(kind.class_name(), "Particle3D");
        assert_eq!(kind.display_name(), "3D Particles");
        assert_eq!(kind.category(), Category::ThreeD);
        assert_eq!(kind.inputs(), &["IMG"] as &[&str]);
        assert_eq!(kind.image_input_count(), 1);
        assert!(!kind.shows_source_thumbnail());
        let params = kind.default_params();
        assert!(params.iter().any(|p| p.key == "lock_scale" && !p.value.as_bool()));
        assert!(params.iter().any(|p| p.key == "shape" && p.value.as_f32() == 1.0));
        assert!(params.iter().any(|p| p.key == "blend" && p.value.as_f32() == 0.0));
        for key in [
            "face_camera",
            "random_rotation",
            "blend",
            "simulation_start",
            "shape",
            "seed",
            "max_particles",
            "birth_rate",
            "radius",
            "width",
            "height",
            "depth",
            "velocity_x",
            "velocity_variance",
            "gravity_y",
            "drag",
            "turbulence",
            "noise_scale",
            "life_min",
            "life_max",
            "size_start",
            "size_end",
            "opacity_start",
            "opacity_end",
            "curve_exponent",
            "spin",
            "motion_blur",
            "colour_start",
            "colour_end",
        ] {
            assert!(params.iter().any(|p| p.key == key), "missing {key}");
        }
        assert!(!params.iter().any(|p| p.key == "particle_model"));
        assert!(!params.iter().any(|p| p.key.starts_with("fx_")));
        assert!(!params.iter().any(|p| p.key == "strength"));
        assert!(NodeKind::from_class("particle3d").is_some());
    }

    #[test]
    fn camera_takes_an_image_plate_without_becoming_a_filter() {
        let kind = NodeKind::Camera3D;
        assert_eq!(kind.inputs(), &["IMG"]);
        assert_eq!(kind.image_input_count(), 1);
        assert_eq!(kind.mask_slot(), usize::MAX);
        // Creating a camera above an image must not splice the camera into
        // that image chain; the plate is wired explicitly in the graph.
        assert_eq!(kind.default_input_slot(), None);
        assert!(kind.is_source());
        assert!(kind.can_send_to_viewer());
        assert!(!kind.is_output());
    }

    #[test]
    fn camera_looks_like_a_transform_node_not_an_image_source() {
        // The renderer still classifies 3D Camera as a source; only the graph
        // presentation uses the compact body instead of the thumbnail box.
        assert!(NodeKind::Camera3D.is_source());
        assert!(!NodeKind::Camera3D.shows_source_thumbnail());
        assert!(!NodeKind::Light3D.shows_source_thumbnail());
        assert!(!NodeKind::Model3D.shows_source_thumbnail());
        assert!(!NodeKind::Material3D.shows_source_thumbnail());
        assert!(!NodeKind::Text3D.shows_source_thumbnail());
        assert!(!NodeKind::Particle3D.shows_source_thumbnail());
        assert!(NodeKind::FileIn.shows_source_thumbnail());
        assert!(NodeKind::Background.shows_source_thumbnail());
    }

    #[test]
    fn camera_tracker_3d_is_a_data_solver_with_tracks_and_camera_sockets() {
        let kind = NodeKind::CameraTracker3D;
        assert_eq!(kind.class_name(), "CameraTracker3D");
        assert_eq!(kind.display_name(), "3D Camera Tracker");
        assert_eq!(kind.category(), Category::ThreeD);
        assert_eq!(kind.inputs(), &["Tracks", "CAM"]);
        assert_eq!(kind.image_input_count(), 0);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert_eq!(kind.default_input_slot(), None);
        assert!(!kind.shows_source_thumbnail());
        let params = kind.default_params();
        assert!(
            params
                .iter()
                .find(|p| p.key == "auto_count")
                .is_some_and(|p| p.max as usize >= 300),
            "Camera Tracker must allow 300 auto trackers"
        );
        assert!(
            params
                .iter()
                .find(|p| p.key == "min_tracks")
                .is_some_and(|p| p.max as usize >= 300),
            "minimum shared tracks must not cap a 300-point solve"
        );
        for key in [
            "points",
            "auto_count",
            "auto_sep",
            "reference",
            "use_project_range",
            "range_start",
            "range_end",
            "threshold_px",
            "iterations",
            "refinement",
            "min_tracks",
            "clear_keys",
            "write_translation",
            "write_rotation",
            "smooth_keys",
            "key_every",
            "fill_gaps",
            "max_jump",
            "track_exclusions",
            "survey_points",
            "ground_tracks",
            "ground_width",
            "ground_depth",
            "ground_status",
            "solve_status",
            "solved_frames",
            "inliers",
            "rejected",
            "rms_error_px",
            "focal_estimated",
            "focal_source",
            "track_count",
            "filtered_tracks",
            "survey_anchored",
            "solve_overlay",
            "solve_data",
        ] {
            assert!(params.iter().any(|p| p.key == key), "missing {key}");
        }
        assert!(!params.iter().any(|p| p.key == "strength"));
        assert!(!params.iter().any(|p| p.key == "pattern" || p.key == "search"));
        assert!(NodeKind::from_class("camera tracker").is_some());
    }

    #[test]
    fn camera_3d_exposes_lens_distortion_controls() {
        let params = NodeKind::Camera3D.default_params();
        for key in ["k1", "k2", "k3", "p1", "p2", "cx", "cy"] {
            assert!(params.iter().any(|p| p.key == key), "missing {key}");
        }
        let principal_x = params.iter().find(|p| p.key == "cx").unwrap();
        assert_eq!(principal_x.value.as_f32(), 0.5);
        let principal_y = params.iter().find(|p| p.key == "cy").unwrap();
        assert_eq!(principal_y.value.as_f32(), 0.5);
    }

    #[test]
    fn card_and_transform_3d_carry_geometry_without_a_matte() {
        for kind in [NodeKind::Card3D, NodeKind::Transform3D] {
            assert_eq!(kind.image_input_count(), 1, "{}", kind.class_name());
            assert_eq!(kind.mask_slot(), usize::MAX, "{}", kind.class_name());
            assert_eq!(kind.default_input_slot(), Some(0));
            assert!(!kind.is_source(), "{}", kind.class_name());
        }
        assert_eq!(NodeKind::Card3D.inputs(), &["IMG"]);
        assert_eq!(NodeKind::Transform3D.inputs(), &["Input"]);
    }

    #[test]
    fn scene_3d_is_a_variadic_geometry_hub_without_a_matte() {
        let kind = NodeKind::Scene3D;
        assert_eq!(kind.inputs(), &["CAM", "Object 1", "Object 2"]);
        assert_eq!(kind.image_input_count(), 1);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert_eq!(kind.default_input_slot(), Some(0));
        assert!(!kind.is_source());
        assert_eq!(kind.display_name(), "3D Scene");
        assert_eq!(kind.class_name(), "Scene3D");
        assert!(kind.default_params().iter().any(|p| p.key == "inherit"));
        assert!(
            kind.default_params().iter().all(|p| p.key != "strength"),
            "a scene hub is geometry, not a pixel operator"
        );

        let mut node = Node::new(1, kind, "Scene1".into(), [0.0, 0.0]);
        assert_eq!(node.input_labels(), vec!["CAM", "Object 1", "Object 2"]);
        assert!(node.set_scene_inputs(5));
        assert_eq!(node.inputs.len(), 5);
        assert_eq!(node.input_labels().len(), 5);
        assert_eq!(node.input_labels()[0], "CAM");
        assert_eq!(node.input_labels()[4], "Object 4");
        assert!(node.set_scene_inputs(100));
        assert_eq!(node.inputs.len(), crate::model::graph::SCENE_MAX_INPUTS);
        assert!(!node.set_scene_inputs(crate::model::graph::SCENE_MAX_INPUTS));
        assert!(!node.set_switch_inputs(3));
    }

    #[test]
    fn camera_tracker_3d_stays_in_the_model_but_is_not_creatable_in_this_build() {
        assert_eq!(NodeKind::CameraTracker3D.class_name(), "CameraTracker3D");
        assert!(NodeKind::ALL.contains(&NodeKind::CameraTracker3D));
        assert!(!NodeKind::CameraTracker3D.is_creatable());

        // Everything else in 3D, including 3D Camera, stays available.
        assert!(NodeKind::Camera3D.is_creatable());
        assert!(NodeKind::Projector3D.is_creatable());
        assert!(NodeKind::Scene3D.is_creatable());

        // Saved comps must still resolve the class name on load.
        assert_eq!(
            NodeKind::from_class("CameraTracker3D"),
            Some(NodeKind::CameraTracker3D)
        );

        let three_d = NodeKind::creatable_of_category(NodeKind::CameraTracker3D.category());
        assert!(three_d.contains(&NodeKind::Camera3D));
        assert!(three_d.contains(&NodeKind::Projector3D));
        assert!(!three_d.contains(&NodeKind::CameraTracker3D));
    }

    #[test]
    fn default_build_gates_vdb_and_camera_tracking_but_ships_particles() {
        use super::{
            CAMERA_TRACKER_3D_ENABLED, PARTICLE_3D_ENABLED, RAYTRACE_RENDER_ENABLED, VDB_ENABLED,
        };

        assert!(!CAMERA_TRACKER_3D_ENABLED);
        assert!(PARTICLE_3D_ENABLED);
        assert_eq!(VDB_ENABLED, cfg!(feature = "vdb-preview"));
        assert!(RAYTRACE_RENDER_ENABLED);
        for (kind, enabled) in [(NodeKind::VdbIn, VDB_ENABLED), (NodeKind::CameraTracker3D, false)] {
            assert!(NodeKind::ALL.contains(&kind), "{kind:?} must load from old comps");
            assert_eq!(kind.is_creatable(), enabled);
            assert!(NodeKind::from_class(kind.class_name()) == Some(kind));
            assert_eq!(NodeKind::creatable_of_category(kind.category()).contains(&kind), enabled);
        }
        assert!(NodeKind::Particle3D.is_creatable());
        assert!(NodeKind::creatable_of_category(Category::ThreeD)
            .contains(&NodeKind::Particle3D));
        for kind in [
            NodeKind::Light3D,
            NodeKind::Model3D,
            NodeKind::Material3D,
            NodeKind::Camera3D,
            NodeKind::Projector3D,
            NodeKind::ScanlineRender,
            NodeKind::RaytraceRender,
        ] {
            assert!(kind.is_creatable(), "{kind:?} must stay in Master");
        }
    }

    #[test]
    fn scanline_render_takes_only_a_scene() {
        let kind = NodeKind::ScanlineRender;
        assert_eq!(kind.inputs(), &["Scene"]);
        assert_eq!(kind.image_input_count(), 1);
        assert_eq!(kind.mask_slot(), usize::MAX);
        // The camera lives on the 3D Scene hub's CAM socket, so the renderer's
        // only socket receives the scene itself.
        assert_eq!(kind.default_input_slot(), Some(0));
        assert!(
            kind.default_params().iter().all(|p| p.key != "mask_channel"),
            "a renderer no longer has a mask socket"
        );
        let backend = kind
            .default_params()
            .into_iter()
            .find(|p| p.key == "backend")
            .expect("the renderer exposes a backend selector");
        assert_eq!(backend.value, crate::model::Value::Enum(0));
        assert_eq!(backend.options, ["CPU", "GPU (experimental)"]);
        let deep = kind
            .default_params()
            .into_iter()
            .find(|p| p.key == "deep_samples")
            .expect("the renderer can emit deep samples for the VDB/deep bridge");
        assert_eq!(deep.value, crate::model::Value::Bool(false));
        assert!(kind.default_params().iter().any(|p| p.key == "max_samples"));
        assert!(kind.is_deep_aware());
    }

    #[test]
    fn raytrace_render_exposes_path_tracer_controls() {
        let kind = NodeKind::RaytraceRender;
        assert_eq!(kind.inputs(), &["Scene"]);
        assert_eq!(kind.image_input_count(), 1);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert_eq!(kind.default_input_slot(), Some(0));
        assert_eq!(kind.category(), Category::ThreeD);
        assert!(kind.is_creatable());
        let params = kind.default_params();
        for key in ["samples", "sequence", "tile", "aov"] {
            assert!(params.iter().any(|p| p.key == key), "missing {key}");
        }
        assert!(params.iter().all(|p| p.key != "strength"));
        assert!(params.iter().all(|p| p.key != "mask_channel"));
    }

    #[test]
    fn model_3d_takes_a_material_data_socket() {
        let kind = NodeKind::Model3D;
        assert_eq!(kind.inputs(), &["Material"]);
        assert_eq!(kind.image_input_count(), 0);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert_eq!(kind.default_input_slot(), Some(0));
        assert!(kind.is_source(), "a material socket is not an image input");
        let params = kind.default_params();
        for key in ["scale_x", "scale_y", "scale_z", "lock_scale", "uniform_scale"] {
            assert!(params.iter().any(|p| p.key == key), "missing {key}");
        }
        let uniform = params
            .iter()
            .find(|p| p.key == "uniform_scale")
            .unwrap();
        assert_eq!(uniform.label, "Uniform Scale");
        assert!(!uniform.value.as_bool());
        assert!(NodeKind::Transform
            .default_params()
            .iter()
            .all(|p| p.key != "uniform_scale"));
    }

    #[test]
    fn uniform_scale_sits_next_to_lock_scale_in_3d_nodes() {
        for kind in [NodeKind::Model3D, NodeKind::Card3D] {
            let params = kind.default_params();
            let lock = params
                .iter()
                .position(|p| p.key == "lock_scale")
                .unwrap_or_else(|| panic!("{kind:?} is missing Lock Scale"));
            let uniform = params
                .iter()
                .position(|p| p.key == "uniform_scale")
                .unwrap_or_else(|| panic!("{kind:?} is missing Uniform Scale"));
            assert_eq!(
                uniform,
                lock + 1,
                "{kind:?} must place Uniform Scale beside Lock Scale"
            );
            assert_eq!(params[lock].group, params[uniform].group);
        }
    }

    #[test]
    fn material_3d_is_an_extensible_data_node() {
        let kind = NodeKind::Material3D;
        // One data socket per PBR channel. HEIGHT stays first so existing
        // projects keep their displacement plate wired.
        assert_eq!(
            kind.inputs(),
            &["DISP", "COLOR", "METAL", "ROUGH", "A"] as &[&str]
        );
        assert_eq!(kind.inputs().len(), crate::model::graph::MATERIAL_INPUT_COUNT);
        assert_eq!(kind.image_input_count(), 0);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert_eq!(kind.category(), Category::ThreeD);
        assert_eq!(kind.class_name(), "Material3D");
        assert_eq!(NodeKind::from_class("pbr"), Some(kind));
        assert_eq!(NodeKind::from_class("material"), Some(kind));
        let params = kind.default_params();
        for key in [
            "material_type",
            "base_color",
            "metallic",
            "roughness",
            "reflection",
            "alpha_cutoff",
            "emissive",
            "displacement_scale",
            "displacement_midlevel",
            "displacement_direction",
            "double_sided",
        ] {
            assert!(params.iter().any(|p| p.key == key), "material missing {key}");
        }
        assert!(params.iter().all(|p| p.key != "strength"));
        let family = params.iter().find(|p| p.key == "material_type").unwrap();
        assert_eq!(family.options, vec!["PBR", "Unlit", "Emission"]);
        let direction = params.iter().find(|p| p.key == "displacement_direction").unwrap();
        assert_eq!(direction.options, vec!["Normal", "X", "Y", "Z"]);
    }

    #[test]
    fn card_3d_defaults_to_a_project_ratio_and_ten_by_ten_mesh() {
        let params = NodeKind::Card3D.default_params();
        let project_ratio = params.iter().find(|p| p.key == "project_ratio").unwrap();
        assert!(matches!(project_ratio.value, Value::Bool(true)));
        let sx = params.iter().find(|p| p.key == "subdiv_x").unwrap();
        let sy = params.iter().find(|p| p.key == "subdiv_y").unwrap();
        assert_eq!(sx.value.as_f32(), 10.0);
        assert_eq!(sy.value.as_f32(), 10.0);
        let angle = params.iter().find(|p| p.key == "bend_angle").unwrap();
        assert_eq!(angle.value.as_f32(), 0.0);
        let axis = params.iter().find(|p| p.key == "bend_axis").unwrap();
        assert_eq!(axis.options, vec!["X", "Y"]);
        let origin = params.iter().find(|p| p.key == "bend_origin").unwrap();
        assert_eq!(origin.value.as_f32(), 0.0);
        let depth = params.iter().find(|p| p.key == "scale_z").unwrap();
        assert_eq!(depth.value.as_f32(), 1.0);
        let uniform = params.iter().find(|p| p.key == "uniform_scale").unwrap();
        assert_eq!(uniform.label, "Uniform Scale");
        assert!(matches!(uniform.value, Value::Bool(false)));
    }

    #[test]
    fn three_d_nodes_expose_the_expected_parameters() {
        let camera = NodeKind::Camera3D.default_params();
        for key in [
            "translate_x",
            "translate_y",
            "translate_z",
            "rotate_x",
            "rotate_y",
            "rotate_z",
            "scale",
            "focal",
            "aperture",
            "projection",
            "near",
            "far",
        ] {
            assert!(camera.iter().any(|p| p.key == key), "camera missing {key}");
        }
        let focal = camera.iter().find(|p| p.key == "focal").unwrap();
        assert_eq!(focal.value.as_f32(), crate::engine::scene::DEFAULT_FOCAL_MM);
        let back = camera.iter().find(|p| p.key == "aperture").unwrap();
        assert_eq!(back.value.as_f32(), crate::engine::scene::DEFAULT_APERTURE_MM);
        let projection = camera.iter().find(|p| p.key == "projection").unwrap();
        assert_eq!(projection.options, crate::engine::scene::PROJECTION_OPTIONS);
        assert_eq!(projection.value.as_f32(), 0.0);
        // A camera has no image, so the universal mask controls do not appear.
        assert!(camera.iter().all(|p| p.key != "mask_channel"));

        let projector = NodeKind::Projector3D.default_params();
        for key in [
            "enabled",
            "translate_x",
            "translate_y",
            "translate_z",
            "rotate_x",
            "rotate_y",
            "rotate_z",
            "scale",
            "focal",
            "aperture",
            "projection",
            "near",
            "far",
            "opacity",
        ] {
            assert!(projector.iter().any(|p| p.key == key), "projector missing {key}");
        }
        // Transform controls are grouped like 3D Camera so the inspector can
        // keep position, rotation and scale apart.
        for key in ["translate_x", "translate_y", "translate_z"] {
            assert_eq!(
                projector.iter().find(|p| p.key == key).unwrap().group.as_str(),
                "Translate"
            );
        }
        for key in ["rotate_x", "rotate_y", "rotate_z"] {
            assert_eq!(
                projector.iter().find(|p| p.key == key).unwrap().group.as_str(),
                "Rotate"
            );
        }
        assert_eq!(
            projector.iter().find(|p| p.key == "scale").unwrap().group.as_str(),
            "Scale"
        );
        assert_eq!(NodeKind::Projector3D.inputs(), &["IMG"] as &[&str]);
        assert_eq!(NodeKind::Projector3D.mask_slot(), usize::MAX);
        assert!(!NodeKind::Projector3D.shows_source_thumbnail());
        assert_eq!(NodeKind::from_class("projector"), Some(NodeKind::Projector3D));

        let card = NodeKind::Card3D.default_params();
        for key in [
            "translate_x",
            "translate_y",
            "translate_z",
            "rotate_x",
            "rotate_y",
            "rotate_z",
            "width",
            "height",
            "opacity",
            "double_sided",
        ] {
            assert!(card.iter().any(|p| p.key == key), "card missing {key}");
        }
        assert_eq!(card.iter().find(|p| p.key == "width").unwrap().value.as_f32(), 1.0);

        let transform = NodeKind::Transform3D.default_params();
        for key in [
            "translate_x",
            "translate_y",
            "translate_z",
            "rotate_x",
            "rotate_y",
            "rotate_z",
            "scale_x",
            "scale_y",
            "scale_z",
        ] {
            assert!(transform.iter().any(|p| p.key == key), "3D transform missing {key}");
        }

        let render = NodeKind::ScanlineRender.default_params();
        // Geometry nodes have no image to blend against, so none of them take
        // the universal Strength control; a card has Opacity instead.
        // Relight3D lives in the 3D tab but is an image operator, so it keeps
        // the universal Strength like the other relight and key tools.
        for kind in NodeKind::of_category(Category::ThreeD) {
            if kind == NodeKind::Relight3D {
                continue;
            }
            assert!(
                kind.default_params().iter().all(|p| p.key != "strength"),
                "{} should not have Strength",
                kind.class_name()
            );
        }
        let samples = render.iter().find(|p| p.key == "samples").unwrap();
        assert_eq!(samples.value.as_f32(), 2.0);
        let background = render.iter().find(|p| p.key == "background").unwrap();
        assert_eq!(background.value.as_color()[3], 0.0);
    }

    #[test]
    fn three_d_script_names_resolve() {
        for (name, kind) in [
            ("Camera3D", NodeKind::Camera3D),
            ("Camera 3D", NodeKind::Camera3D),
            ("3D Camera", NodeKind::Camera3D),
            ("camera", NodeKind::Camera3D),
            ("CameraTracker3D", NodeKind::CameraTracker3D),
            ("Camera Tracker 3D", NodeKind::CameraTracker3D),
            ("3D Camera Tracker", NodeKind::CameraTracker3D),
            ("camsolver", NodeKind::CameraTracker3D),
            ("track3d", NodeKind::CameraTracker3D),
            ("Light3D", NodeKind::Light3D),
            ("Light 3D", NodeKind::Light3D),
            ("3D Light", NodeKind::Light3D),
            ("light", NodeKind::Light3D),
            ("pointlight", NodeKind::Light3D),
            ("Card3D", NodeKind::Card3D),
            ("Card 3D", NodeKind::Card3D),
            ("3D Card", NodeKind::Card3D),
            ("card", NodeKind::Card3D),
            ("plane3d", NodeKind::Card3D),
            ("Projector3D", NodeKind::Projector3D),
            ("Projector 3D", NodeKind::Projector3D),
            ("3D Projector", NodeKind::Projector3D),
            ("projector", NodeKind::Projector3D),
            ("Scene3D", NodeKind::Scene3D),
            ("Scene 3D", NodeKind::Scene3D),
            ("3D Scene", NodeKind::Scene3D),
            ("scene", NodeKind::Scene3D),
            ("merge3d", NodeKind::Scene3D),
            ("Transform3D", NodeKind::Transform3D),
            ("Transform 3D", NodeKind::Transform3D),
            ("axis", NodeKind::Transform3D),
            ("Model3D", NodeKind::Model3D),
            ("Model 3D", NodeKind::Model3D),
            ("3D Model", NodeKind::Model3D),
            ("model", NodeKind::Model3D),
            ("glb", NodeKind::Model3D),
            ("abc", NodeKind::Model3D),
            ("alembic", NodeKind::Model3D),
            ("Material3D", NodeKind::Material3D),
            ("Material 3D", NodeKind::Material3D),
            ("3D Material", NodeKind::Material3D),
            ("pbr", NodeKind::Material3D),
            ("Text3D", NodeKind::Text3D),
            ("Text 3D", NodeKind::Text3D),
            ("3D Text", NodeKind::Text3D),
            ("Particle3D", NodeKind::Particle3D),
            ("Particle 3D", NodeKind::Particle3D),
            ("3D Particles", NodeKind::Particle3D),
            ("3D Particle", NodeKind::Particle3D),
            ("ScanlineRender", NodeKind::ScanlineRender),
            ("Scanline Render", NodeKind::ScanlineRender),
            ("render", NodeKind::ScanlineRender),
            ("RaytraceRender", NodeKind::RaytraceRender),
            ("Raytrace Render", NodeKind::RaytraceRender),
            ("raytrace", NodeKind::RaytraceRender),
            ("pathtrace", NodeKind::RaytraceRender),
        ] {
            assert_eq!(NodeKind::from_class(name), Some(kind), "{name}");
        }
        // Round-tripping through serde keeps the class name stable.
        for kind in NodeKind::of_category(Category::ThreeD) {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(serde_json::from_str::<NodeKind>(&json).unwrap(), kind);
            assert!(!kind.describe().is_empty());
        }
    }

    #[test]
    fn three_d_display_names_use_the_3d_prefix() {
        for (kind, expected) in [
            (NodeKind::Camera3D, "3D Camera"),
            (NodeKind::CameraTracker3D, "3D Camera Tracker"),
            (NodeKind::Card3D, "3D Card"),
            (NodeKind::Projector3D, "3D Projector"),
            (NodeKind::Light3D, "3D Light"),
            (NodeKind::Scene3D, "3D Scene"),
            (NodeKind::Model3D, "3D Model"),
            (NodeKind::Material3D, "3D Material"),
            (NodeKind::Text3D, "3D Text"),
            (NodeKind::Particle3D, "3D Particles"),
            (NodeKind::VdbIn, "VDB Volume"),
            (NodeKind::Transform3D, "Transform 3D"),
            (NodeKind::ScanlineRender, "Scanline Render"),
            (NodeKind::RaytraceRender, "Raytrace Render"),
        ] {
            assert_eq!(kind.display_name(), expected, "{}", kind.class_name());
            assert_eq!(kind.shelf_label(), expected, "{}", kind.class_name());
        }
    }

    #[test]
    fn file_out_is_a_sink_without_a_mask_slot() {
        let kind = NodeKind::FileOut;
        assert_eq!(kind.inputs(), &["Input"]);
        assert_eq!(kind.image_input_count(), 1);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert!(!kind.is_source());
        assert!(kind.is_output());
        assert!(!kind.can_send_to_viewer());
        assert!(kind.default_params().iter().all(|p| p.key != "strength"));
    }

    #[test]
    fn file_io_and_viewer_do_not_offer_animation_controls() {
        for kind in [
            NodeKind::FileOut,
            NodeKind::FileIn,
            NodeKind::Viewer,
        ] {
            assert!(!kind.supports_animation_controls(), "{kind:?}");
        }
        assert!(!NodeKind::FileOut.can_send_to_viewer());
        assert!(!NodeKind::FileOut.offers_viewer_action());
        assert!(!NodeKind::Viewer.offers_viewer_action());
        assert!(NodeKind::FileIn.offers_viewer_action());
        assert!(NodeKind::Grade.supports_animation_controls());
    }

    #[test]
    fn every_node_with_an_image_can_reach_the_viewer() {
        // FileOut is the deliberate exception: it is a writer, not an image.
        assert!(!NodeKind::FileOut.can_send_to_viewer());
        assert!(NodeKind::FileIn.can_send_to_viewer());
        assert!(NodeKind::Grade.can_send_to_viewer());
        assert!(NodeKind::Viewer.can_send_to_viewer());
        assert!(NodeKind::Null.can_send_to_viewer());
    }

    #[test]
    fn null_has_one_input_one_output_and_no_mask() {
        let kind = NodeKind::Null;
        assert_eq!(kind.inputs(), &["Input"]);
        assert_eq!(kind.image_input_count(), 1);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert!(!kind.is_source());
        assert!(!kind.is_output());
    }

    #[test]
    fn default_input_slot_prefers_background_over_foreground() {
        use NodeKind::*;
        for kind in [Merge, ZCompose, Lightwrap] {
            assert_eq!(kind.default_input_slot(), Some(1), "{kind:?}");
            assert_eq!(kind.inputs()[1], "Background");
        }
        for kind in [Blur, Grade, Transform, Roto, Viewer, FileOut, Switch] {
            assert_eq!(kind.default_input_slot(), Some(0), "{kind:?}");
        }
        for kind in [FileIn, Background, ColorWheel, Ramp, Text, Backdrop] {
            assert_eq!(kind.default_input_slot(), None, "{kind:?}");
        }
    }

    #[test]
    fn backdrop_is_a_graph_only_annotation() {
        use NodeKind::*;
        let kind = Backdrop;
        assert_eq!(kind.category(), Category::Other);
        assert_eq!(kind.class_name(), "Backdrop");
        assert_eq!(kind.inputs(), &[] as &[&str]);
        assert_eq!(kind.image_input_count(), 0);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert!(!kind.is_source());
        assert!(!kind.is_output());
        assert!(!kind.is_mask_source());
        assert_eq!(NodeKind::from_class("Backdrop"), Some(Backdrop));
        let params = kind.default_params();
        for key in ["label", "color", "width", "height"] {
            assert!(params.iter().any(|p| p.key == key), "missing {}", key);
        }
        assert!(!params.iter().any(|p| p.key == "strength"));
    }

    #[test]
    fn viewer_is_an_image_tool_with_a_and_b_buffers() {
        let kind = NodeKind::Viewer;
        assert_eq!(kind.category(), Category::Image);
        assert_eq!(kind.class_name(), "Viewer");
        assert_eq!(kind.inputs(), &["A", "B"]);
        assert_eq!(kind.image_input_count(), 2);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert!(!kind.is_source());
        assert!(!kind.is_output());
        assert!(NodeKind::of_category(Category::Image).contains(&kind));
        let params = kind.default_params();
        assert_eq!(params[0].key, "slot");
        assert_eq!(params[0].value, crate::model::Value::Int(1));
        assert_eq!(params[1].key, "compare");
        assert_eq!(params[2].key, "wipe");
        assert_eq!(params.len(), 3, "Viewer has no Strength control");
    }

    #[test]
    fn wizam_is_an_image_tool() {
        let kind = NodeKind::RotoBrush;
        assert_eq!(kind.display_name(), "WizaM");
        assert_eq!(kind.category(), Category::Image);
        assert!(NodeKind::of_category(Category::Image).contains(&kind));
        assert!(!NodeKind::of_category(Category::Key).contains(&kind));
    }

    #[test]
    fn channels_manager_uses_new_name_and_keeps_shuffle_compatibility() {
        let kind = NodeKind::ChannelsManager;
        assert_eq!(kind.category(), Category::Color);
        assert_eq!(kind.class_name(), "ChannelsManager");
        assert_eq!(kind.display_name(), "Channels Manager");
        assert_eq!(kind.inputs(), &["A", "B", "Mask"]);
        assert_eq!(NodeKind::from_class("Channels Manager"), Some(kind));
        assert_eq!(NodeKind::from_class("channelsmanager"), Some(kind));
        assert_eq!(NodeKind::from_class("Shuffle"), Some(kind));
        assert_eq!(serde_json::to_string(&kind).unwrap(), "\"ChannelsManager\"");
        let legacy: NodeKind = serde_json::from_str("\"Shuffle\"").unwrap();
        assert_eq!(legacy, kind);
    }

    #[test]
    fn depth_map_generator_is_a_filter_with_model_and_depth_controls() {
        let kind = NodeKind::DepthMap;
        assert_eq!(kind.category(), Category::Filter);
        assert_eq!(kind.class_name(), "DepthMap");
        assert_eq!(kind.display_name(), "Depth Map Generator");
        assert_eq!(kind.shelf_label(), "Depth Map Gen");
        assert_eq!(kind.inputs(), &["Input", "Mask"]);
        assert_eq!(NodeKind::from_class("Depth Map"), Some(kind));
        assert_eq!(NodeKind::from_class("Depth Map Generator"), Some(kind));
        assert_eq!(NodeKind::from_class("depthmap"), Some(kind));
        assert_eq!(NodeKind::from_class("DepthAnything"), Some(kind));
        assert_eq!(
            serde_json::to_string(&kind).unwrap(),
            "\"DepthMap\""
        );
        let legacy: NodeKind = serde_json::from_str("\"Depth Map\"").unwrap();
        assert_eq!(legacy, kind);
        let legacy: NodeKind = serde_json::from_str("\"Depth Map Generator\"").unwrap();
        assert_eq!(legacy, kind);

        let params = kind.default_params();
        for key in [
            "provider",
            "method",
            "detail",
            "adjust_levels",
            "near_limit",
            "gamma",
            "postprocessing",
            "edge_blur",
            "contract_expand",
            "model",
            "runtime",
            "size",
            "cache",
            "invert",
            "normalize",
            "smooth",
            "output",
            "write_z",
            "mix",
        ] {
            let param = params.iter().find(|p| p.key == key);
            assert!(param.is_some(), "missing {key}");
            assert!(param.unwrap().value.is_animatable(), "{key} must be keyable");
        }
        let default = |key: &str| params.iter().find(|p| p.key == key).unwrap();
        // New nodes stay usable without a model or runtime. DA2 Small is the
        // recommended learned provider, but the artist opts in explicitly.
        assert_eq!(
            default("provider").value.as_i32(),
            crate::engine::depth_map::DEPTH_PROVIDER_PROCEDURAL as i32
        );
        assert_eq!(
            default("method").value.as_f32(),
            crate::engine::procedural_depth::METHOD_LANDSCAPE as f32
        );
        assert!(!default("adjust_levels").value.as_bool());
        assert_eq!(default("near_limit").value.as_f32(), 0.2);
        assert_eq!(default("gamma").value.as_f32(), 1.0);
        assert!(!default("postprocessing").value.as_bool());
        assert_eq!(default("edge_blur").value.as_f32(), 0.75);
        assert_eq!(default("contract_expand").value.as_f32(), 0.0);
        let size = default("size");
        assert_eq!(size.value.as_f32(), 518.0);
        assert_eq!(size.step, 14.0);
    }

    #[test]
    fn normal_map_generator_exposes_the_reference_controls() {
        let kind = NodeKind::NormalMap;
        assert_eq!(kind.category(), Category::Filter);
        assert_eq!(kind.class_name(), "NormalMap");
        assert_eq!(kind.display_name(), "Normal Map Generator");
        assert_eq!(kind.shelf_label(), "Normal Map Gen");
        assert_eq!(kind.inputs(), &["Input", "Mask"]);
        assert_eq!(NodeKind::from_class("Normal Map"), Some(kind));
        assert_eq!(NodeKind::from_class("Normal Map Generator"), Some(kind));
        assert_eq!(NodeKind::from_class("normalmap"), Some(kind));
        assert_eq!(NodeKind::from_class("Normal"), Some(kind));
        let legacy: NodeKind = serde_json::from_str("\"Normal Map\"").unwrap();
        assert_eq!(legacy, kind);
        let legacy: NodeKind = serde_json::from_str("\"Normal Map Generator\"").unwrap();
        assert_eq!(legacy, kind);

        let params = kind.default_params();
        for key in [
            "method",
            "source",
            "normal_strength",
            "detail",
            "blur",
            "sharpen",
            "black_level",
            "white_level",
            "gamma",
            "invert_height",
            "wrap",
            "invert_y",
            "write_height",
            "mix",
        ] {
            assert!(params.iter().any(|p| p.key == key), "missing {key}");
        }
        let strength = params.iter().find(|p| p.key == "normal_strength").unwrap();
        assert_eq!(strength.value.as_f32(), 1.5);
        assert_eq!(strength.step, 0.05);
        assert!(params.iter().any(|p| p.key == "strength"));
    }

    #[test]
    fn film_look_and_relight2d_use_the_requested_shelf_categories() {
        assert_eq!(NodeKind::FilmLook.category(), Category::Filter);
        assert_eq!(NodeKind::Relight2D.category(), Category::Color);
    }

    #[test]
    fn relight2d_exposes_a_border_light_and_pass_controls() {
        let kind = NodeKind::Relight2D;
        assert_eq!(kind.category(), Category::Color);
        assert_eq!(kind.class_name(), "Relight2D");
        assert_eq!(kind.display_name(), "Relight2D");
        assert_eq!(kind.inputs(), &["Input", "Normal", "Z", "Mask"]);
        assert_eq!(kind.image_input_count(), 3);
        assert_eq!(kind.mask_slot(), 3);
        assert_eq!(NodeKind::from_class("Relight2D"), Some(kind));
        assert_eq!(NodeKind::from_class("Relight"), Some(kind));
        assert_eq!(NodeKind::from_class("Relight 2D"), Some(kind));
        let legacy: NodeKind = serde_json::from_str("\"Relight\"").unwrap();
        assert_eq!(legacy, kind);

        let params = kind.default_params();
        for key in [
            "light_x",
            "light_y",
            "light_height",
            "light_color",
            "diffuse",
            "exposure",
            "specular",
            "shininess",
            "invert_y",
            "normal_strength",
            "depth_source",
            "depth_influence",
            "mix",
            "strength",
        ] {
            assert!(params.iter().any(|p| p.key == key), "missing {key}");
        }
        let x = params.iter().find(|p| p.key == "light_x").unwrap();
        let y = params.iter().find(|p| p.key == "light_y").unwrap();
        assert_eq!(x.value.as_f32(), 1.0);
        assert!((y.value.as_f32() - 0.62).abs() < 1e-6);
        let depth = params.iter().find(|p| p.key == "depth_source").unwrap();
        assert_eq!(depth.options, crate::engine::DEPTH_SOURCE_OPTIONS);
        assert_eq!(depth.value.as_f32(), crate::engine::DEPTH_SOURCE_Z_PASS as f32);
    }

    #[test]
    fn relight3d_uses_a_camera_and_three_aov_passes() {
        let kind = NodeKind::Relight3D;
        assert_eq!(kind.category(), Category::ThreeD);
        assert_eq!(kind.class_name(), "Relight3D");
        assert_eq!(kind.display_name(), "Relight 3D");
        assert_eq!(
            kind.inputs(),
            &["Input", "Camera", "Normal", "Z", "Position", "Mask"]
        );
        assert_eq!(kind.image_input_count(), 4);
        assert_eq!(kind.mask_slot(), 5);
        assert_eq!(NodeKind::from_class("Relight3D"), Some(kind));
        assert_eq!(NodeKind::from_class("Relight 3D"), Some(kind));
        assert_eq!(NodeKind::from_class("3DRelight"), Some(kind));

        let params = kind.default_params();
        for key in [
            "camera_node",
            "auto_camera",
            "normal_space",
            "invert_y",
            "normal_strength",
            "position_space",
            "depth_source",
            "depth_space",
            "ambient",
            "use_image_albedo",
            "diffuse",
            "specular",
            "roughness",
            "output_mode",
            "mix",
            "strength",
        ] {
            assert!(params.iter().any(|p| p.key == key), "missing {key}");
        }
        for i in 1..=4 {
            for suffix in [
                "enable", "type", "x", "y", "z", "dx", "dy", "dz", "color", "intensity",
                "radius",
            ] {
                let key = format!("light{i}_{suffix}");
                assert!(
                    params.iter().any(|p| p.key == key),
                    "missing {key}"
                );
            }
        }
        let normal = params.iter().find(|p| p.key == "normal_space").unwrap();
        assert_eq!(
            normal.options,
            crate::engine::relight3d::NORMAL_SPACE_OPTIONS
        );
    }

    #[test]
    fn defocus_has_a_z_input_and_depth_controls() {
        let kind = NodeKind::Defocus;
        assert_eq!(kind.inputs(), &["Input", "Z", "Mask"]);
        assert_eq!(kind.image_input_count(), 2);
        assert_eq!(kind.mask_slot(), 2);
        assert!(!kind.is_source());
        assert!(kind.describe().contains("Z buffer"));

        let params = kind.default_params();
        for key in [
            "use_z",
            "depth",
            "focus",
            "range",
            "near_blur",
            "far_blur",
            "invert_z",
            "radius",
            "mix",
        ] {
            assert!(params.iter().any(|p| p.key == key), "missing {}", key);
        }
        let depth = params.iter().find(|p| p.key == "depth").unwrap();
        assert_eq!(depth.options, crate::engine::DEFOCUS_DEPTH_OPTIONS);
        assert_eq!(depth.value.as_i32(), crate::engine::DEFOCUS_DEPTH_Z_PASS as i32);
    }

    #[test]
    fn z_compose_offers_the_generated_depth_pass() {
        let params = NodeKind::ZCompose.default_params();
        let depth = params.iter().find(|p| p.key == "depth").unwrap();
        assert_eq!(depth.options, crate::engine::DEPTH_SOURCE_OPTIONS);
        assert_eq!(depth.value.as_i32(), 0);
    }

    #[test]
    fn mask_controls_follow_the_mask_slot() {
        let blur = NodeKind::Blur.default_params();
        let channel = blur.iter().find(|p| p.key == "mask_channel").unwrap();
        assert_eq!(channel.options, crate::engine::MASK_CHANNEL_OPTIONS);
        assert_eq!(channel.value.as_i32(), 0);
        assert!(blur.iter().any(|p| p.key == "mask_invert"));
        let combine = blur.iter().find(|p| p.key == "mask_combine").unwrap();
        assert_eq!(combine.options, crate::engine::MASK_COMBINE_OPTIONS);
        assert_eq!(combine.value.as_i32(), 0);

        for kind in [NodeKind::FileOut, NodeKind::Null, NodeKind::Switch] {
            let params = kind.default_params();
            assert!(params.iter().all(|p| p.key != "mask_channel"));
            assert!(params.iter().all(|p| p.key != "mask_invert"));
            assert!(params.iter().all(|p| p.key != "mask_combine"));
        }
    }

    #[test]
    fn mask_sources_are_recognised_for_graph_dragging() {
        for kind in [
            NodeKind::DrawMask,
            NodeKind::Roto,
            NodeKind::Cryptomatte,
            NodeKind::LumaKey,
            NodeKind::ChromaKey,
            NodeKind::DiffKey,
            NodeKind::Speck,
        ] {
            assert!(kind.is_mask_source(), "{}", kind.class_name());
        }
        for kind in [NodeKind::Blur, NodeKind::FileIn, NodeKind::Merge, NodeKind::Null] {
            assert!(!kind.is_mask_source(), "{}", kind.class_name());
        }
    }

    #[test]
    fn cryptomatte_is_a_key_node_with_source_override() {
        let kind = NodeKind::Cryptomatte;
        assert_eq!(kind.category(), Category::Key);
        assert_eq!(kind.inputs(), &["Input", "Mask"]);
        assert_eq!(kind.image_input_count(), 1);
        assert_eq!(kind.mask_slot(), 1);
        assert!(NodeKind::of_category(Category::Key).contains(&kind));
        assert!(NodeKind::from_class("cryptomatte").is_some());

        let params = kind.default_params();
        for key in [
            "path", "view_mode", "set", "objects", "gain", "threshold", "invert",
        ] {
            assert!(params.iter().any(|p| p.key == key), "missing {}", key);
        }
        assert_eq!(
            params.iter().find(|p| p.key == "view_mode").unwrap().value,
            Value::Enum(crate::engine::exr_io::CRYPTO_VIEW_COMBINED)
        );
        assert_eq!(kind.describe(), "Generate a matte from EXR Cryptomatte object IDs");
    }

    #[test]
    fn speckcolor_has_pikcolor_defaults_and_ranges() {
        let kind = NodeKind::SpeckColor;
        assert_eq!(kind.category(), Category::Key);
        assert_eq!(kind.inputs(), &["Source", "InM", "Mask"]);
        assert_eq!(kind.image_input_count(), 2);
        assert_eq!(kind.mask_slot(), 2);
        assert!(!kind.is_mask_source());
        assert_eq!(NodeKind::from_class("Speck Color"), Some(kind));

        let params = kind.default_params();
        let get = |key: &str| params.iter().find(|p| p.key == key).unwrap();
        assert_eq!(get("screenType").options, crate::engine::SPECK_COLOR_SCREEN_OPTIONS);
        assert_eq!(get("screenType").value.as_i32(), 1);
        assert_eq!(get("size").value.as_f32(), 10.0);
        assert_eq!(get("off").min, -1.0);
        assert_eq!(get("off").max, 1.0);
        assert_eq!(get("mult").min, 0.0);
        assert_eq!(get("mult").max, 2.0);
        assert_eq!(get("filt").value.as_bool(), true);
        assert_eq!(get("level").value.as_f32(), 1.0);
    }

    #[test]
    fn tracker_nodes_are_transform_tools_with_animatable_points() {
        let tracker = NodeKind::Tracking2D;
        assert_eq!(tracker.category(), Category::Transform);
        assert_eq!(tracker.inputs(), &["Input", "Mask"]);
        assert_eq!(tracker.mask_slot(), 1);
        assert!(NodeKind::of_category(Category::Transform).contains(&tracker));
        assert!(NodeKind::from_class("tracking2d").is_some());
        let params = tracker.default_params();
        for key in [
            "points", "track", "reference", "mode", "pattern", "search", "score", "predict",
            "min_score", "margin", "action", "pre_blur", "ref_mode", "model", "jitter",
        ] {
            assert!(params.iter().any(|p| p.key == key), "missing {}", key);
        }
        assert_eq!(params.iter().find(|p| p.key == "pattern").unwrap().value.as_vec2(), [21.0, 21.0]);
        assert_eq!(params.iter().find(|p| p.key == "search").unwrap().value.as_vec2(), [71.0, 71.0]);
        assert_eq!(params.iter().find(|p| p.key == "score").unwrap().value.as_i32(), 3);
        assert!((params.iter().find(|p| p.key == "predict").unwrap().value.as_f32() - 1.0).abs() < 1e-6);
        assert!((params.iter().find(|p| p.key == "min_score").unwrap().value.as_f32() - 0.75).abs() < 1e-6);
        assert!((params.iter().find(|p| p.key == "margin").unwrap().value.as_f32() - 0.05).abs() < 1e-6);
        assert_eq!(params.iter().find(|p| p.key == "action").unwrap().value.as_i32(), 0);
        assert!((params.iter().find(|p| p.key == "pre_blur").unwrap().value.as_f32() - 0.9).abs() < 1e-6);
        assert_eq!(params.iter().find(|p| p.key == "ref_mode").unwrap().value.as_i32(), 0);
        // Natron's Tracker opens on "None" and a similarity transform, so
        // adding one never warps the plate on its own.
        assert_eq!(params.iter().find(|p| p.key == "mode").unwrap().value.as_i32(), 6);
        assert_eq!(params.iter().find(|p| p.key == "model").unwrap().value.as_i32(), 3);
        assert_eq!(params.iter().find(|p| p.key == "jitter").unwrap().value.as_i32(), 10);
        match &params.iter().find(|p| p.key == "points").unwrap().value {
            Value::Points(points) => assert_eq!(points.len(), 1),
            other => panic!("expected track points, got {:?}", other),
        }

        let planar = NodeKind::PlanarTracker;
        assert_eq!(planar.category(), Category::Transform);
        assert_eq!(planar.inputs(), &["Input", "Mask"]);
        assert!(NodeKind::from_class("planartracker").is_some());
        let params = planar.default_params();
        for key in ["points", "reference", "mode", "pattern", "search", "grid", "min_score"] {
            assert!(params.iter().any(|p| p.key == key), "missing {}", key);
        }
        match &params.iter().find(|p| p.key == "points").unwrap().value {
            Value::Points(points) => assert_eq!(points.len(), 4),
            other => panic!("expected corners, got {:?}", other),
        }
        assert_eq!(
            params.iter().find(|p| p.key == "mode").unwrap().value,
            Value::Enum(crate::engine::tracking::planar_mode::TRACK_ONLY)
        );
    }

    #[test]
    fn switch_is_a_layer_node_with_growable_inputs() {
        let kind = NodeKind::Switch;
        assert_eq!(kind.category(), Category::Layer);
        assert_eq!(kind.inputs(), &["Input 0", "Input 1"]);
        assert_eq!(kind.image_input_count(), 2);
        assert_eq!(kind.mask_slot(), usize::MAX);
        assert!(!kind.is_source());

        let mut node = super::super::graph::Node::new(1, kind, "Switch1".into(), [0.0, 0.0]);
        assert_eq!(node.input_labels(), vec!["Input 0", "Input 1"]);
        assert!(node.set_switch_inputs(12));
        assert_eq!(node.inputs.len(), 12);
        assert_eq!(node.input_labels().last().unwrap(), "Input 11");
        assert_eq!(node.param("which").unwrap().max, i32::MAX as f32);
        assert!(node.set_switch_inputs(2));
        assert_eq!(node.inputs.len(), 2);
    }

    #[test]
    fn legacy_draw_mask_class_now_maps_to_roto() {
        let kind = NodeKind::DrawMask;
        assert_eq!(kind.category(), Category::Image);
        // The old node is kept only for loading old files; it is not offered.
        assert!(!NodeKind::of_category(Category::Image).contains(&kind));
        assert!(!NodeKind::of_category(Category::Key).contains(&kind));
        assert_eq!(kind.inputs(), &["Mask"]);
        assert!(kind.is_source());
        let params = kind.default_params();
        let points = params
            .iter()
            .find(|p| p.key == "points")
            .expect("points parameter");
        match &points.value {
            super::super::param::Value::Points(p) => assert_eq!(p.len(), 4),
            other => panic!("expected points, got {:?}", other),
        }
        assert_eq!(NodeKind::from_class("drawmask"), Some(NodeKind::Roto));
        assert_eq!(NodeKind::from_class("Draw Mask"), Some(NodeKind::Roto));
    }

    #[test]
    fn legacy_transform_classes_now_create_one_transform_node() {
        let transform = NodeKind::Transform;
        assert_eq!(transform.class_name(), "Transform");
        assert_eq!(transform.category(), Category::Transform);
        assert_eq!(transform.inputs(), &["Input", "Mask"]);
        assert!(NodeKind::of_category(Category::Transform).contains(&transform));
        for key in [
            "x",
            "y",
            "scale_x",
            "scale_y",
            "angle",
            "center_x",
            "center_y",
            "wrap",
        ] {
            assert!(
                transform.default_params().iter().any(|p| p.key == key),
                "Transform is missing {}",
                key
            );
        }
        for legacy in ["Move2D", "move 2d", "Rotate", "Scale", "Transform"] {
            assert_eq!(
                NodeKind::from_class(legacy),
                Some(transform),
                "{} should create Transform",
                legacy
            );
        }
        for legacy in [NodeKind::Move2D, NodeKind::Rotate, NodeKind::Scale] {
            assert!(
                !NodeKind::ALL.contains(&legacy),
                "{} must not be offered in the tool catalog",
                legacy.class_name()
            );
        }
    }

    #[test]
    fn roto_is_a_layered_mask_source_with_natron_controls() {
        let kind = NodeKind::Roto;
        assert_eq!(kind.category(), Category::Image);
        assert_eq!(kind.class_name(), "Roto");
        assert_eq!(kind.inputs(), &["Source", "Mask"]);
        assert!(!kind.is_source());
        assert!(kind.is_mask_source());
        assert!(NodeKind::of_category(Category::Image).contains(&kind));
        assert_eq!(NodeKind::from_class("roto"), Some(kind));
        let params = kind.default_params();
        for key in [
            "shapes",
            "layers",
            "active",
            "shape",
            "feather_enabled",
            "softness",
            "invert",
            "points",
            "output_components",
            "mix",
            "motion_blur_samples",
            "motion_blur_shutter",
            "motion_blur_offset",
            "overlay_color",
            "paint_tool",
            "brush_size",
            "brush_hardness",
            "brush_spacing",
            "brush_opacity",
            "build_up",
            "clone_time_offset",
            "clone_translate",
            "clone_filter",
            "track_enable",
            "track_node",
        ] {
            assert!(params.iter().any(|p| p.key == key), "missing {}", key);
        }
        let fresh = super::super::graph::Node::new(1, kind, "Roto1".into(), [0.0, 0.0]);
        assert!(crate::engine::roto::decode(&fresh).is_empty());
        assert!(fresh.points("points").is_empty());
    }

    #[test]
    fn wizmask_is_an_image_category_matte_source() {
        let kind = NodeKind::RotoBrush;
        assert_eq!(kind.category(), Category::Image);
        assert_eq!(kind.class_name(), "WizaM");
        assert_eq!(kind.display_name(), "WizaM");
        assert_eq!(kind.inputs(), &["Source", "Mask"]);
        assert!(!kind.is_source());
        assert!(kind.is_mask_source());
        assert!(NodeKind::of_category(Category::Image).contains(&kind));
        assert!(!NodeKind::of_category(Category::Key).contains(&kind));
        for alias in ["WizaM", "Wiza M", "WizMask", "RotoBrush", "MagicMask", "Matte Brush"] {
            assert_eq!(NodeKind::from_class(alias), Some(kind), "{alias}");
        }
        let params = kind.default_params();
        for key in [
            "brush_mode",
            "brush_size",
            "brush_strokes",
            "iterations",
            "working_size",
            "edge_feather",
            "propagate",
            "propagate_source",
        ] {
            assert!(params.iter().any(|p| p.key == key), "missing {}", key);
        }
    }

    #[test]
    fn gpu_preview_toggle_is_limited_to_shader_backed_nodes() {
        for kind in [
            NodeKind::Add,
            NodeKind::Brightness,
            NodeKind::ContrastLum,
            NodeKind::ContrastRGB,
            NodeKind::Gamma,
            NodeKind::Invert,
            NodeKind::Fade,
            NodeKind::Expand,
            NodeKind::Compress,
            NodeKind::Clamp,
            NodeKind::ColorCorrect,
            NodeKind::ColorSpace,
            NodeKind::Merge,
        ] {
            assert!(kind.gpu_preview_toggle(), "{}", kind.class_name());
            let gpu = kind
                .default_params()
                .into_iter()
                .find(|p| p.key == "gpu")
                .expect("GPU parameter");
            assert_eq!(gpu.value.as_bool(), true);
            assert_eq!(gpu.label, "Accelerate Preview");
        }
        for kind in [
            NodeKind::FileIn,
            NodeKind::FileOut,
            NodeKind::Background,
            NodeKind::Blur,
            NodeKind::Tracking2D,
            NodeKind::Ofx,
            NodeKind::Viewer,
            NodeKind::Null,
        ] {
            assert!(!kind.gpu_preview_toggle(), "{}", kind.class_name());
            assert!(kind.default_params().iter().all(|p| p.key != "gpu"));
        }
    }

    #[test]
    fn adjust_hsv_value_is_unbounded() {
        let value = NodeKind::AdjustHSV
            .default_params()
            .into_iter()
            .find(|p| p.key == "val")
            .expect("Adjust HSV has a Value parameter");
        assert!(value.is_unbounded(), "Value must have no artificial cap");
        assert!(!value.has_bounded_range());
        assert_eq!(value.min, f32::MIN);
        assert_eq!(value.max, f32::MAX);
        assert!(value.max > 1.0, "Value must be able to exceed 1");
    }

    #[test]
    fn filter_parameters_and_universal_strength_are_keyable() {
        let mut filter_count = 0;
        for kind in NodeKind::ALL {
            if kind.category() != Category::Filter {
                continue;
            }
            filter_count += 1;
            let params = kind.default_params();
            assert!(
                params.iter().any(|p| p.key == "strength"),
                "{} missing Strength",
                kind.class_name()
            );
            for mut param in params {
                assert!(
                    param.value.is_animatable(),
                    "{} on {} is not animatable",
                    param.key,
                    kind.class_name()
                );
                let value = param.value.clone();
                let interp = param.value.default_interp();
                param.set_key(1.0, value, interp);
                assert!(param.is_animated());
            }
        }
        assert!(filter_count > 0);
    }

    #[test]
    fn normalize_is_a_filter_with_depth_channel_and_range() {
        assert_eq!(NodeKind::Normalize.category(), Category::Filter);
        assert_eq!(NodeKind::Normalize.inputs(), &["Input", "Mask"]);
        assert_eq!(NodeKind::Normalize.class_name(), "Normalize");
        let params = NodeKind::Normalize.default_params();
        let channel = params.iter().find(|p| p.key == "channel").unwrap();
        assert_eq!(
            channel.value,
            Value::Enum(crate::engine::DEPTH_SOURCE_Z_PASS)
        );
        assert!(channel.options.iter().any(|o| o == "Z Pass"));
        let range = params.iter().find(|p| p.key == "range").unwrap();
        assert_eq!(range.value, Value::Float(10000.0));
        assert!(params.iter().any(|p| p.key == "strength"));
    }

    #[test]
    fn color_correct_has_no_mix_and_hue_curves_is_retired() {
        let params = NodeKind::ColorCorrect.default_params();
        assert!(!params.iter().any(|p| p.key == "mix"));
        assert!(params.iter().any(|p| p.key == "strength"));
        assert!(!NodeKind::ALL.contains(&NodeKind::HueCurves));
        assert_eq!(
            NodeKind::from_class("HueCurves"),
            Some(NodeKind::AdjustHSV),
            "legacy HueCurves resolves to its replacement"
        );
    }

    #[test]
    fn under_and_mix_are_retired_from_the_catalog() {
        assert!(NodeKind::from_class("Under").is_none());
        assert!(NodeKind::from_class("Mix").is_none());
        assert!(!NodeKind::ALL.iter().any(|k| k.class_name() == "Mix"));
        assert!(!NodeKind::ALL.iter().any(|k| k.class_name() == "Under"));
    }

    #[test]
    fn reformat_has_presets_and_no_scale_controls() {
        let params = NodeKind::Reformat.default_params();
        let position = |key: &str| params.iter().position(|p| p.key == key).unwrap();
        assert!(position("preset") < position("width"));
        assert!(position("mode") > position("black_outside"));

        let preset = params.iter().find(|p| p.key == "preset").unwrap();
        assert_eq!(preset.options, REFORMAT_PRESET_OPTIONS);
        assert_eq!(preset.value, Value::Enum(5));
        let mode = params.iter().find(|p| p.key == "mode").unwrap();
        assert_eq!(mode.options, REFORMAT_TYPE_OPTIONS);
        assert!(!mode.options.iter().any(|o| o == "Scale"));
        assert!(!params.iter().any(|p| p.key == "scale_x" || p.key == "scale_y"));

        assert_eq!(reformat_preset_dimensions(7), Some((3840, 2160)));
        assert_eq!(reformat_preset_dimensions(0), None);
        assert_eq!(reformat_preset_index(3840, 2160), 7);
        assert_eq!(reformat_preset_index(1234, 567), 0);
    }

    #[test]
    fn natron_nodes_are_catalogued_with_natron_semantics() {
        use std::collections::HashSet;

        let expected = [
            (
                NodeKind::Crop,
                Category::Transform,
                "Crop",
                &["Input", "Mask"][..],
                &["left", "top", "right", "bottom", "softness", "reformat", "black_outside"][..],
            ),
            (
                NodeKind::Reformat,
                Category::Transform,
                "Reformat",
                &["Input", "Mask"][..],
                &["preset", "width", "height", "force", "center", "black_outside", "mode"][..],
            ),
            (
                NodeKind::Erode,
                Category::Filter,
                "Erode",
                &["Input", "Mask"][..],
                &["size_x", "size_y", "mode", "iterations", "boundary", "unpremult", "mix"][..],
            ),
            (
                NodeKind::ZCompose,
                Category::Layer,
                "ZCompose",
                &["Foreground", "Background", "Mask"][..],
                &["depth", "reverse", "softness", "mix", "max_samples"][..],
            ),
            (
                NodeKind::DeepToFlat,
                Category::Deep,
                "DeepToFlat",
                &["Input"][..],
                &[][..],
            ),
            (
                NodeKind::DeepFromFlat,
                Category::Deep,
                "DeepFromFlat",
                &["Input"][..],
                &["default_z", "max_samples"][..],
            ),
            (
                NodeKind::DeepMerge,
                Category::Deep,
                "DeepMerge",
                &["A", "B"][..],
                &["opacity", "holdout", "reverse", "max_samples"][..],
            ),
            (
                NodeKind::DeepCompress,
                Category::Deep,
                "DeepCompress",
                &["Input"][..],
                &["max_samples", "mode"][..],
            ),
            (
                NodeKind::DeepHoldout,
                Category::Deep,
                "DeepHoldout",
                &["A", "B"][..],
                &["max_samples"][..],
            ),
            (
                NodeKind::DeepTransform,
                Category::Deep,
                "DeepTransform",
                &["Input"][..],
                &[
                    "x",
                    "y",
                    "scale_x",
                    "scale_y",
                    "angle",
                    "center_x",
                    "center_y",
                    "wrap",
                    "z_offset",
                    "max_samples",
                ][..],
            ),
            (
                NodeKind::DeepBlur,
                Category::Deep,
                "DeepBlur",
                &["Input"][..],
                &["radius", "passes", "z_tolerance", "max_samples"][..],
            ),
            (
                NodeKind::ColorLookup,
                Category::Color,
                "ColorLookup",
                &["Input", "Mask"][..],
                &[
                    "curve_master",
                    "curve_red",
                    "curve_green",
                    "curve_blue",
                    "curve_alpha",
                    "channel_master",
                    "channel_r",
                    "channel_g",
                    "channel_b",
                    "channel_a",
                    "range_min",
                    "range_max",
                    "master_mode",
                    "luma_math",
                    "clamp_black",
                    "clamp_white",
                ][..],
            ),
            (
                NodeKind::FrameHold,
                Category::Layer,
                "FrameHold",
                &["Input", "Mask"][..],
                &["frame", "increment"][..],
            ),
            (
                NodeKind::ChannelsManager,
                Category::Color,
                "ChannelsManager",
                &["A", "B", "Mask"][..],
                &[
                    "output_layer",
                    "channel_r",
                    "channel_g",
                    "channel_b",
                    "channel_a",
                    "set_gba_from_r",
                    "components",
                    "alpha_state",
                ][..],
            ),
            (
                NodeKind::Grade,
                Category::Color,
                "Grade",
                &["Input", "Mask"][..],
                &[
                    "black_point", "white_point", "lift", "gain", "multiply", "offset", "gamma",
                    "reverse",
                ][..],
            ),
            (
                NodeKind::FilmLook,
                Category::Filter,
                "FilmLook",
                &["Input", "Mask"][..],
                &[
                    "grain_amount",
                    "grain_size",
                    "grain_color",
                    "grain_seed",
                    "grain_tone_response",
                    "halation_amount",
                    "halation_size",
                    "halation_threshold",
                    "halation_color",
                    "bleach",
                    "gate_amount",
                    "gate_speed",
                    "gate_seed",
                    "vignette_amount",
                    "vignette_size",
                    "vignette_softness",
                    "vignette_aspect",
                    "dust_amount",
                    "dust_size",
                    "dust_seed",
                    "tint",
                    "tint_strength",
                    "lut_enable",
                    "lut_file",
                    "lut_mix",
                    "mix",
                ][..],
            ),
            (
                NodeKind::Unpremult,
                Category::Layer,
                "Unpremult",
                &["Input", "Mask"][..],
                &["channel", "clamp"][..],
            ),
            (
                NodeKind::Premult,
                Category::Layer,
                "Premult",
                &["Input", "Mask"][..],
                &["channel", "clamp"][..],
            ),
            (
                NodeKind::Lightwrap,
                Category::Key,
                "Lightwrap",
                &["Foreground", "Background", "Mask"][..],
                &["size", "spread", "softness", "gain", "mix", "mode"][..],
            ),
            (
                NodeKind::ColorSuppress,
                Category::Color,
                "ColorSuppress",
                &["Input", "Mask"][..],
                &[
                    "red_suppress", "green_suppress", "blue_suppress", "cyan_suppress",
                    "magenta_suppress", "yellow_suppress", "output_mode", "preserve_luma",
                    "luma_math",
                ][..],
            ),
            (
                NodeKind::Saturation,
                Category::Color,
                "Saturation",
                &["Input", "Mask"][..],
                &["saturation", "luma_math", "clamp_black", "clamp_white"][..],
            ),
            (
                NodeKind::IDistort,
                Category::Filter,
                "IDistort",
                &["Input", "UV", "Mask"][..],
                &[
                    "channel_u", "channel_v", "channel_a", "unpremult_uv", "uv_offset",
                    "uv_scale", "filter", "clamp", "black_outside",
                ][..],
            ),
            (
                NodeKind::DirectionalBlur,
                Category::Filter,
                "DirectionalBlur",
                &["Input", "Mask"][..],
                &[
                    "translate", "rotate", "scale", "uniform", "skew_x", "skew_y", "skew_order",
                    "amount", "center", "invert", "samples", "centered", "fading",
                ][..],
            ),
            (
                NodeKind::Godray,
                Category::Filter,
                "Godray",
                &["Input", "Mask"][..],
                &[
                    "scale", "center", "from_color", "to_color", "gamma", "steps", "max",
                ][..],
            ),
            (
                NodeKind::Soften,
                Category::Filter,
                "Soften",
                &["Input", "Mask"][..],
                &["amount", "size", "uniform", "filter"][..],
            ),
            (
                NodeKind::GridWarp,
                Category::Filter,
                "GridWarp",
                &["Input", "Mask"][..],
                &["columns", "rows", "points", "clamp", "mix"][..],
            ),
            (
                NodeKind::Deform,
                Category::Filter,
                "Deform",
                &["Input", "UV", "Mask"][..],
                &[
                    "deformer", "clamp", "black_outside", "mix", "heat_amplitude", "channel_u",
                    "jaggedness", "wobble_strength", "wave_shape",
                ][..],
            ),
            (
                NodeKind::Speck,
                Category::Key,
                "Speck",
                &["Fg", "PFg", "C", "Bg", "InM", "OutM", "Mask"][..],
                &[
                    "screenType",
                    "color",
                    "noKey",
                    "redWeight",
                    "blueGreenWeight",
                    "alphaBias",
                    "despillBias",
                    "despillBiasIsAlphaBias",
                    "ss",
                    "clampAlpha",
                    "screenClipMin",
                    "screenClipMax",
                    "screenReplace",
                    "screenReplaceColor",
                    "sourceAlphaHandling",
                    "insideReplace",
                    "insideReplaceColor",
                    "ubl",
                    "ubc",
                    "colorspace",
                    "show",
                ][..],
            ),
            (
                NodeKind::SpeckColor,
                Category::Key,
                "SpeckColor",
                &["Source", "InM", "Mask"][..],
                &[
                    "screenType",
                    "size",
                    "off",
                    "mult",
                    "erode",
                    "multi",
                    "filt",
                    "level",
                ][..],
            ),
            (
                NodeKind::HeatDistortion,
                Category::Filter,
                "HeatDistortion",
                &["Input", "Mask"][..],
                &[
                    "amplitude",
                    "scale",
                    "octaves",
                    "seed",
                    "evolution",
                    "direction",
                    "clamp",
                    "mix",
                ][..],
            ),
            (
                NodeKind::LensDistorsion,
                Category::Filter,
                "LensDistorsion",
                &["Input", "Mask"][..],
                &[
                    "k1",
                    "k2",
                    "center",
                    "squeeze",
                    "asymmetric",
                    "direction",
                    "output_mode",
                    "filter",
                    "black_outside",
                    "mix",
                ][..],
            ),
            (
                NodeKind::STMap,
                Category::Transform,
                "STMap",
                &["UV", "Source", "Mask"][..],
                &[
                    "channel_u",
                    "channel_v",
                    "channel_a",
                    "unpremult_uv",
                    "uv_offset",
                    "uv_scale",
                    "v_origin",
                    "wrap_u",
                    "wrap_v",
                    "filter",
                    "clamp",
                    "black_outside",
                    "mix",
                ][..],
            ),
            (
                NodeKind::ContactSheet,
                Category::Image,
                "ContactSheet",
                &["Input 1"][..],
                &[
                    "resolution", "rows_columns", "gap", "center", "row_order", "col_order",
                    "frame_range", "absolute", "selection", "selection_input", "selection_frame",
                ][..],
            ),
            (
                NodeKind::Retime,
                Category::Transform,
                "Retime",
                &["Input", "Mask"][..],
                &["reverse", "speed", "warp", "filter"][..],
            ),
            (
                NodeKind::EdgeDetect,
                Category::Filter,
                "EdgeDetect",
                &["Input", "Mask"][..],
                &[
                    "filter", "multi_channel", "blur_size", "erode_size", "nms", "premult", "mix",
                ][..],
            ),
            (
                NodeKind::DepthMap,
                Category::Filter,
                "DepthMap",
                &["Input", "Mask"][..],
                &[
                    "provider", "method", "detail", "adjust_levels", "near_limit", "gamma",
                    "postprocessing", "edge_blur", "contract_expand", "model", "runtime", "size",
                    "cache", "invert", "normalize", "smooth", "output", "write_z", "mix",
                ][..],
            ),
            (
                NodeKind::NormalMap,
                Category::Filter,
                "NormalMap",
                &["Input", "Mask"][..],
                &[
                    "method", "source", "normal_strength", "detail", "blur", "sharpen",
                    "black_level", "white_level", "gamma", "invert_height", "wrap", "invert_y",
                    "write_height", "mix",
                ][..],
            ),
            (
                NodeKind::Relight2D,
                Category::Color,
                "Relight2D",
                &["Input", "Normal", "Z", "Mask"][..],
                &[
                    "light_x",
                    "light_y",
                    "light_height",
                    "light_color",
                    "diffuse",
                    "exposure",
                    "specular",
                    "shininess",
                    "invert_y",
                    "normal_strength",
                    "depth_source",
                    "depth_influence",
                    "mix",
                ][..],
            ),
            (
                NodeKind::Degrain,
                Category::Filter,
                "Degrain",
                &["Input", "Mask"][..],
                &[
                    "method",
                    "temporal_frames",
                    "temporal_amount",
                    "motion_threshold",
                    "spatial_amount",
                    "spatial_radius",
                    "edge_threshold",
                    "mix",
                ][..],
            ),
            (
                NodeKind::Precomp,
                Category::Image,
                "Precomp",
                &[][..],
                &[
                    "project", "output_node", "write_node", "pre_render", "sequence", "first",
                    "last", "on_error",
                ][..],
            ),
            (
                NodeKind::Custools,
                Category::Other,
                "Custools",
                &["Input", "Mask"][..],
                &["custools_file", "custools_name", "custools_description"][..],
            ),
            (
                NodeKind::RaytraceRender,
                Category::ThreeD,
                "RaytraceRender",
                &["Scene"][..],
                &["samples", "sequence", "tile", "aov"][..],
            ),
            (
                NodeKind::VdbIn,
                Category::ThreeD,
                "VdbIn",
                &[][..],
                &[
                    "path", "sequence", "seq_first", "seq_last", "seq_step", "seq_start", "grids",
                    "density_grid", "emission_grid", "density_scale", "volume_steps",
                    "coordinate_system", "cache_frames", "translate_x", "translate_y",
                    "translate_z", "scale", "lock_scale",
                ][..],
            ),
        ];

        assert_eq!(NodeKind::ALL.len(), 99);
        let mut classes = HashSet::new();
        for (kind, category, class, inputs, keys) in expected {
            assert_eq!(kind.category(), category, "{}", class);
            assert_eq!(kind.class_name(), class);
            assert_eq!(kind.inputs(), inputs, "{}", class);
            assert!(NodeKind::of_category(category).contains(&kind), "{}", class);
            assert!(classes.insert(class), "duplicate class {}", class);
            assert_eq!(NodeKind::from_class(class), Some(kind));
            let params = kind.default_params();
            for key in keys {
                assert!(params.iter().any(|p| p.key == *key), "{} missing {}", class, key);
            }
            if kind != NodeKind::VdbIn
                && kind != NodeKind::RaytraceRender
                && !kind.is_deep_aware()
            {
                assert!(params.iter().any(|p| p.key == "strength"), "{} missing Strength", class);
            }
        }

        for (spelling, kind) in [
            ("Color Lookup", NodeKind::ColorLookup),
            ("Frame Hold", NodeKind::FrameHold),
            ("Z compose", NodeKind::ZCompose),
            ("Grade Node", NodeKind::Grade),
            ("Film Look", NodeKind::FilmLook),
            ("Custom Tool", NodeKind::Custools),
            ("Relight", NodeKind::Relight2D),
            ("DeGrain", NodeKind::Degrain),
            ("Color Suppress", NodeKind::ColorSuppress),
            ("Directional Blur", NodeKind::DirectionalBlur),
            ("GodRays", NodeKind::Godray),
            ("DirBlur", NodeKind::DirectionalBlur),
            ("PIK", NodeKind::Speck),
            ("Special Keyer", NodeKind::Speck),
            ("PIKColor", NodeKind::SpeckColor),
            ("LensDistortion", NodeKind::LensDistorsion),
            ("Lens Distortion", NodeKind::LensDistorsion),
            ("ST Map", NodeKind::STMap),
            ("Contact Sheet", NodeKind::ContactSheet),
            ("Edge Detect", NodeKind::EdgeDetect),
            ("Pre Comp", NodeKind::Precomp),
            ("Retime", NodeKind::Retime),
        ] {
            assert_eq!(NodeKind::from_class(spelling), Some(kind), "{}", spelling);
        }
    }

    #[test]
    fn deform_tab_parameters_do_not_shadow_universal_strength() {
        let params = NodeKind::Deform.default_params();
        let mut keys = std::collections::HashSet::new();
        for p in &params {
            assert!(
                keys.insert(p.key.clone()),
                "Deform has duplicate parameter key {}",
                p.key
            );
        }
        let wobble = params
            .iter()
            .find(|p| p.key == "wobble_strength")
            .expect("Wobble strength control");
        assert_eq!(wobble.label, "Strength");
        assert_eq!(wobble.group, "Wobble");
        let strength = params
            .iter()
            .find(|p| p.key == "strength")
            .expect("universal strength control");
        assert_ne!(strength.group, "Wobble");
        assert_eq!(
            NodeKind::Deform.default_params()[0].value.as_f32(),
            0.0,
            "Deform should start on the Heat tab"
        );
    }

    #[test]
    fn grade_colour_controls_cover_linear_float_values() {
        let params = NodeKind::Grade.default_params();
        for key in [
            "black_point",
            "white_point",
            "lift",
            "gain",
            "multiply",
            "offset",
            "gamma",
        ] {
            let p = params.iter().find(|p| p.key == key).unwrap();
            assert!(p.max > 1.0, "{} max should allow linear HDR", key);
            assert!(p.min <= 0.0, "{} min should allow negative grading", key);
        }
    }

    #[test]
    fn multimerge_defines_ten_foreground_control_sets() {
        assert_eq!(NodeKind::MultiMerge.class_name(), "MultiMerge");
        assert_eq!(NodeKind::MultiMerge.category(), Category::Layer);
        assert_eq!(NodeKind::MultiMerge.mask_slot(), usize::MAX);
        assert_eq!(NodeKind::MultiMerge.default_input_slot(), Some(MULTIMERGE_BG_SLOT));

        let params = NodeKind::MultiMerge.default_params();
        for index in 0..MULTIMERGE_MAX_FOREGROUNDS {
            let keys = [
                multimerge_blend_key(index),
                multimerge_opacity_key(index),
                multimerge_mask_channel_key(index),
                multimerge_mask_invert_key(index),
            ];
            for key in keys {
                let param = params.iter().find(|p| p.key == key).unwrap();
                assert_eq!(param.group, format!("FG{index}"));
            }
            let opacity = params
                .iter()
                .find(|p| p.key == multimerge_opacity_key(index))
                .unwrap();
            assert_eq!(opacity.value, Value::Float(1.0));
            let channel = params
                .iter()
                .find(|p| p.key == multimerge_mask_channel_key(index))
                .unwrap();
            assert_eq!(channel.value, Value::Enum(0));
        }
        assert!(params.iter().all(|p| !p.key.starts_with("fg10_")));
    }

    #[test]
    fn grid_warp_points_are_clamped_to_their_authored_cells() {
        let mut points = grid_warp_points(7, 4);
        // Top-row point shoved almost into row two, like a baked bad wiggle.
        points[2].pos = [0.272_948_7, 0.221_207_05];
        let clamped = clamp_grid_warp_points(&points, 7, 4);
        let max_dy = GRID_WARP_CELL_EXCURSION / 3.0;
        assert!((clamped[2].pos[0] - points[2].pos[0]).abs() < 1e-6);
        assert!((clamped[2].pos[1] - max_dy).abs() < 1e-6);
        assert_eq!(clamped[2].falloff, points[2].falloff);
        assert_eq!(clamped.len(), points.len());
    }

    #[test]
    fn grid_wiggle_preset_creates_a_visible_pixel_amplitude_parameter() {
        use crate::model::ExpressionLanguage;

        let mut node = Node::new(1, NodeKind::GridWarp, "GridWarp".into(), [0.0, 0.0]);
        assert!(node.param(GRID_WIGGLE_AMOUNT_KEY).is_none());

        assert!(set_grid_wiggle(
            &mut node,
            ExpressionLanguage::Native,
            GRID_WIGGLE_AMOUNT_DEFAULT
        ));
        assert_eq!(node.f(GRID_WIGGLE_AMOUNT_KEY), GRID_WIGGLE_AMOUNT_DEFAULT);
        let param = node.param(GRID_WIGGLE_AMOUNT_KEY).unwrap();
        assert_eq!(param.label, "Wiggle Amount (px)");
        assert_eq!(param.group, "Animation");
        assert_eq!(param.max, GRID_WIGGLE_AMOUNT_MAX);
        assert_eq!(param.step, 1.0);
        assert_eq!(
            node.param("points").unwrap().expression.as_deref(),
            Some("wiggle(3, thisnode.wiggle_amount / min(width, height), 1, 0.5)")
        );

        assert!(!set_grid_wiggle(
            &mut node,
            ExpressionLanguage::Native,
            GRID_WIGGLE_AMOUNT_DEFAULT
        ));
        assert!(set_grid_wiggle(
            &mut node,
            ExpressionLanguage::Native,
            35.0
        ));
        assert_eq!(node.f(GRID_WIGGLE_AMOUNT_KEY), 35.0);
        assert!(set_grid_wiggle(
            &mut node,
            ExpressionLanguage::Native,
            999.0
        ));
        assert_eq!(node.f(GRID_WIGGLE_AMOUNT_KEY), GRID_WIGGLE_AMOUNT_MAX);
        assert_eq!(
            node.param("points").unwrap().expression.as_deref(),
            Some("wiggle(3, thisnode.wiggle_amount / min(width, height), 1, 0.5)")
        );
        assert_eq!(
            grid_wiggle_expression(ExpressionLanguage::Python),
            "wiggle(3, thisnode[\"wiggle_amount\"] / min(width, height), 1, 0.5)"
        );
    }

    #[test]
    fn grid_wave_preset_creates_live_controls_and_axis_expression() {
        let mut node = Node::new(1, NodeKind::GridWarp, "GridWarp".into(), [0.0, 0.0]);
        for key in [
            GRID_WAVE_AMOUNT_KEY,
            GRID_WAVE_CYCLES_KEY,
            GRID_WAVE_SPEED_KEY,
            GRID_WAVE_AXIS_KEY,
        ] {
            assert!(node.param(key).is_none());
        }

        assert!(set_grid_wave(&mut node));
        assert_eq!(node.f(GRID_WAVE_AMOUNT_KEY), GRID_WAVE_AMOUNT_DEFAULT);
        assert_eq!(node.f(GRID_WAVE_CYCLES_KEY), GRID_WAVE_CYCLES_DEFAULT);
        assert_eq!(node.f(GRID_WAVE_SPEED_KEY), GRID_WAVE_SPEED_DEFAULT);
        assert_eq!(node.i(GRID_WAVE_AXIS_KEY), 0);
        let axis = node.param(GRID_WAVE_AXIS_KEY).unwrap();
        assert_eq!(axis.label, "Wave Axis");
        assert_eq!(axis.group, "Animation");
        assert_eq!(
            axis.options.iter().map(String::as_str).collect::<Vec<_>>(),
            GRID_WAVE_AXIS_OPTIONS
        );
        for key in [
            GRID_WAVE_AMOUNT_KEY,
            GRID_WAVE_CYCLES_KEY,
            GRID_WAVE_SPEED_KEY,
        ] {
            assert_eq!(node.param(key).unwrap().group, "Animation");
        }

        let expression = node.param("points").unwrap().expression.as_deref().unwrap();
        assert!(expression.starts_with("[(x + ("));
        assert!(expression.contains(", y + ("));
        assert!(expression.contains(" for x, y, f in value]"));
        assert!(expression.contains("thisnode[\"wave_amount\"] / min(width, height)"));
        assert!(expression.contains("thisnode[\"wave_cycles\"]"));
        assert!(expression.contains("thisnode[\"wave_speed\"]"));
        assert!(expression.contains("thisnode[\"wave_axis\"] != 2"));
        assert!(expression.contains("thisnode[\"wave_axis\"] != 1"));
        assert_eq!(
            node.param("points").unwrap().expression_language,
            crate::model::ExpressionLanguage::Python
        );

        node.set_f(GRID_WAVE_AMOUNT_KEY, 33.0);
        node.param_mut(GRID_WAVE_AXIS_KEY).unwrap().value = Value::Enum(2);
        assert!(!set_grid_wave(&mut node));
        assert_eq!(node.f(GRID_WAVE_AMOUNT_KEY), 33.0);
        assert_eq!(node.i(GRID_WAVE_AXIS_KEY), 2);
    }

    #[test]
    fn grid_resize_interpolates_a_coarse_flat_mesh() {
        let coarse = grid_warp_points(2, 2);
        let dense = resample_grid_points(&coarse, 2, 2, 7, 4);
        let expected = grid_warp_points(7, 4);
        assert_eq!(dense.len(), expected.len());
        for (actual, wanted) in dense.iter().zip(&expected) {
            assert!((actual.pos[0] - wanted.pos[0]).abs() < 1e-6);
            assert!((actual.pos[1] - wanted.pos[1]).abs() < 1e-6);
        }
    }

    #[test]
    fn grid_resize_round_trip_keeps_a_flat_mesh() {
        let original = grid_warp_points(7, 4);
        let small = resample_grid_points(&original, 7, 4, 3, 3);
        let back = resample_grid_points(&small, 3, 3, 7, 4);
        assert_eq!(back.len(), original.len());
        for (actual, wanted) in back.iter().zip(&original) {
            assert!((actual.pos[0] - wanted.pos[0]).abs() < 1e-5);
            assert!((actual.pos[1] - wanted.pos[1]).abs() < 1e-5);
        }
    }

    #[test]
    fn grid_point_count_infers_the_source_lattice() {
        assert_eq!(grid_dims_for_point_count(28, 8, 4), Some([7, 4]));
        assert_eq!(grid_dims_for_point_count(28, 7, 5), Some([7, 4]));
        assert_eq!(grid_dims_for_point_count(9, 7, 4), Some([3, 3]));
        assert_eq!(grid_dims_for_point_count(5, 7, 4), None);
    }

    #[test]
    fn file_in_exposes_proxy_controls() {
        let params = NodeKind::FileIn.default_params();
        let proxy = params
            .iter()
            .find(|p| p.key == "proxy")
            .expect("FileIn has a proxy toggle");
        assert_eq!(proxy.value.as_bool(), true);
        let scale = params
            .iter()
            .find(|p| p.key == "proxy_scale")
            .expect("FileIn has a proxy scale");
        assert_eq!(scale.value.as_i32(), 2, "1/4 is the default proxy scale");
        assert!(params.iter().any(|p| p.key == "proxy_folder"));
    }

    #[test]
    fn roto_exposes_an_output_format_selector() {
        let params = NodeKind::Roto.default_params();
        let format = params
            .iter()
            .find(|p| p.key == "output_format")
            .expect("Roto has an output format parameter");
        assert_eq!(format.value.as_i32(), 0, "Project is the default");
        let width = params
            .iter()
            .find(|p| p.key == "output_width")
            .expect("Roto has a custom width");
        assert_eq!(width.value.as_i32(), 1920);
        assert!(params.iter().any(|p| p.key == "output_height"));
        assert!(crate::engine::roto::is_managed_param("output_format"));
    }

    #[test]
    fn contact_sheet_starts_with_one_clip_and_fills_from_the_top() {
        assert_eq!(NodeKind::ContactSheet.inputs(), &["Input 1"]);
        let row_order = NodeKind::ContactSheet
            .default_params()
            .into_iter()
            .find(|p| p.key == "row_order")
            .expect("ContactSheet has a row order parameter");
        assert_eq!(row_order.value.as_i32(), 0, "TopBottom is the default");
        let resolution = NodeKind::ContactSheet
            .default_params()
            .into_iter()
            .find(|p| p.key == "resolution")
            .expect("ContactSheet has a resolution parameter");
        assert_eq!(resolution.min, 16.0);
        assert_eq!(resolution.max, 32768.0);
        let grid = NodeKind::ContactSheet
            .default_params()
            .into_iter()
            .find(|p| p.key == "rows_columns")
            .expect("ContactSheet has a grid parameter");
        assert_eq!(grid.min, 1.0);
        assert_eq!(grid.max, 64.0);
    }
}
