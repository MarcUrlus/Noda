use egui::{Color32, FontId, Pos2, Rect, RichText, Stroke, TextStyle, Vec2};
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::engine::exr_io::CryptomatteSet;
use crate::engine::CameraExportKind;
use crate::model::anim::Interp;
use crate::model::{
    multimerge_blend_key, multimerge_foreground_count, multimerge_mask_channel_key,
    multimerge_mask_invert_key, multimerge_opacity_key, reformat_preset_dimensions, Category,
    ExpressionLanguage, Format, MaskPoint, Node, NodeId, NodeKind, NodePreset, Param, Preferences,
    Project, Value, MATERIAL_COLOR_SLOT, MATERIAL_CUTOFF_SLOT, MATERIAL_HEIGHT_SLOT,
    MATERIAL_METAL_SLOT, MATERIAL_ROUGH_SLOT, MULTIMERGE_MAX_FOREGROUNDS,
    MULTIMERGE_MIN_FOREGROUNDS, SCENE_MAX_INPUTS, SCENE_MIN_INPUTS, SWITCH_MIN_INPUTS,
};
use crate::ui::{color_lookup, project_settings, roto, theme, Action};
use crate::script::{eval_expression_text, validate_expression_text};

/// Decimal places shown in inspector readouts. Stored values stay f32.
const DISPLAY_DECIMALS: usize = 4;

/// Compact horizontal sliders with a graduation strip underneath.
const SLIDER_HEIGHT: f32 = 7.0;
const TICK_HEIGHT: f32 = 9.0;
const GRADUATIONS: usize = 4;

/// Colour used for the small ƒ marker beside an expression-driven control.
const EXPRESSION_COLOR: Color32 = Color32::from_rgb(214, 158, 246);

/// Finite full-width measurement for widgets that should fill the inspector.
///
/// `desired_width(f32::INFINITY)` makes egui allocate an infinite widget rect.
/// That can produce non-finite hit-test geometry, which crashed the main
/// thread when the Camera Tracker solve progress bar appeared.
fn finite_full_width(ui: &egui::Ui) -> f32 {
    ui.available_size_before_wrap().x.max(96.0)
}

/// Light grey outline for an unkeyed control, so the key square is easy to find.
const KEY_SQUARE_IDLE: Color32 = Color32::from_rgb(176, 176, 176);
/// Brighter grey outline for a control that has keys elsewhere on the timeline.
const KEY_SQUARE_ANIMATED: Color32 = Color32::from_rgb(212, 212, 212);

/// Orange used when a parameter name is hovered or has just been reset.
const RESET_ORANGE: Color32 = Color32::from_rgb(230, 148, 28);
const RESET_FLASH_SECONDS: f32 = 0.35;

/// Nodes that keep the classic flat parameter grid. Everything else gets
/// foldable parameter groups; these three are deliberately excluded because
/// their controls are either file/transport chrome or a bare image readout.
fn node_has_drawers(kind: NodeKind) -> bool {
    !matches!(
        kind,
        NodeKind::Viewer | NodeKind::FileIn | NodeKind::FileOut
    )
}

/// MultiMerge stores knobs for all ten foregrounds so saved comps never lose
/// values, but the inspector only shows the slots that exist on the node.
fn multimerge_param_hidden(node: &Node, key: &str) -> bool {
    if node.kind != NodeKind::MultiMerge {
        return false;
    }
    let count = multimerge_foreground_count(node.inputs.len());
    (count..MULTIMERGE_MAX_FOREGROUNDS).any(|index| {
        key == multimerge_blend_key(index)
            || key == multimerge_opacity_key(index)
            || key == multimerge_mask_channel_key(index)
            || key == multimerge_mask_invert_key(index)
    })
}

/// 3D Camera folds Clipping into Lens and FBX Import into Backdrop so the
/// compact panel matches the artist's mental model rather than raw metadata.
fn camera3d_group(key: &str) -> &'static str {
    match key {
        "translate_x" | "translate_y" | "translate_z" => "Translate",
        "rotate_x" | "rotate_y" | "rotate_z" => "Rotate",
        "scale" => "Scale",
        "focal" | "aperture" | "projection" | "ortho_height" | "near" | "far" => "Lens",
        "k1" | "k2" | "k3" | "p1" | "p2" | "cx" | "cy" => "Distortion",
        _ => "Backdrop",
    }
}

fn drawer_group<'a>(kind: NodeKind, key: &str, raw: &'a str) -> &'a str {
    if kind == NodeKind::Camera3D {
        camera3d_group(key)
    } else {
        raw
    }
}

/// Text parameters that are file paths and therefore get a browse button.
fn param_is_path(kind: NodeKind, key: &str) -> bool {
    key == "path"
        || key == "lut_file"
        || key == "model_path"
        || key == "custools_file"
        || (kind == NodeKind::Light3D && key == "hdri_path")
        || (kind == NodeKind::Camera3D && key == "bg_path")
        || (kind == NodeKind::DepthMap && matches!(key, "model" | "runtime"))
}

/// HDRI files are picked rarely but typed never, so their button says what it
/// does instead of hiding behind the generic ellipsis.
fn browse_button_label(kind: NodeKind, key: &str) -> &'static str {
    if kind == NodeKind::Light3D && key == "hdri_path" {
        "Load"
    } else {
        "…"
    }
}

/// Secondary groups start folded. Primary transforms and the first group of
/// each node stay open so a node never opens as a column of closed headings.
fn drawer_default_open(group: &str) -> bool {
    !matches!(
        group,
        "Options"
            | "Performance"
            | "Output"
            | "Channels"
            | "Sampling"
            | "Report"
            | "Solve"
            | "Survey"
            | "Track Filter"
            | "Mapping"
            | "Lens"
            | "Distortion"
            | "Clipping"
            | "Backdrop"
            | "FBX Import"
            | "Physics"
            | "Area"
            | "Spot"
            | "Light Linking"
            | "Mesh"
            | "Bend"
            | "Geometry"
            | "Paragraph"
            | "Style"
            | "Paint"
            | "Clone"
            | "Planar Track"
            | "Viewer"
            | "Motion Blur"
            | "Items"
            | "Active Shape"
            | "Curve"
            | "LUT"
            | "Grain"
            | "Halation"
            | "Stock"
            | "Vignette"
            | "Dust & Hairs"
            | "Secondary"
            | "Suppress"
            | "Screen Matte"
            | "Replace"
            | "Despill"
            | "Finesse"
            | "Matte"
            | "Levels"
            | "Height"
            | "Warp"
            | "Pre-render"
    )
}

fn drawer_group_id(node: NodeId, group: &str) -> egui::Id {
    egui::Id::new(("noda-parameter-drawer", node, group.to_string()))
}

fn drawer_group_open(ui: &egui::Ui, node: NodeId, group: &str) -> bool {
    ui.data_mut(|data| {
        *data.get_temp_mut_or_insert_with(drawer_group_id(node, group), || {
            drawer_default_open(group)
        })
    })
}

fn set_drawer_group_open(ui: &egui::Ui, node: NodeId, group: &str, open: bool) {
    ui.data_mut(|data| data.insert_temp(drawer_group_id(node, group), open));
}

/// A filled triangle, matching the marker painted by egui's CollapsingHeader
/// (and therefore the one beside "Driven controls"). An outlined square was
/// too easy to confuse with the key squares on the right of each row.
pub(crate) fn paint_drawer_triangle(ui: &egui::Ui, rect: Rect, open: bool) {
    let points = if open {
        vec![rect.left_top(), rect.right_top(), rect.center_bottom()]
    } else {
        vec![
            rect.left_top(),
            rect.right_center(),
            rect.left_bottom(),
        ]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        theme::TEXT_DIM,
        Stroke::NONE,
    ));
}

fn drawer_group_help(group: &str) -> String {
    let specific = match group {
        "Translate" => "Position in world units. X/Y/Z are keyable and can be linked for combined drags.",
        "Rotate" => "Euler rotation in degrees. Use the key squares on the right to animate a move.",
        "Scale" => "Uniform scale of the rig; 1.0 is real-world size.",
        "Lens" => "Focal length, film back, projection mode, orthographic height and clip planes. Together they define the field of view.",
        "Distortion" => "Brown-Conrady radial/tangential distortion and the principal point.",
        "Backdrop" => "Backdrop still, plate distance and FBX unit scale. A wired IMG input replaces the still and hides it here.",
        "Options" | "Performance" => "Less frequently used controls. Click the triangle to show them.",
        "Sampling" => "Quality controls for this operator. Raise them for final renders, lower them while interacting.",
        "Output" => "What this node writes to its output, including channel selection.",
        "Solve" | "Survey" | "Report" | "Track Filter" => "Solver and reporting controls. Usually only needed after a solve.",
        _ => "",
    };
    if specific.is_empty() {
        format!("Controls in the {group} group. Click the title to fold or unfold them.")
    } else {
        specific.to_string()
    }
}

fn camera3d_param_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "translate_x" => "Camera position along world X. Key this to move the camera sideways.",
        "translate_y" => "Camera position along world Y.",
        "translate_z" => "Camera position along world Z. A 35 mm camera usually looks down -Z.",
        "rotate_x" => "Euler pitch in degrees.",
        "rotate_y" => "Euler yaw in degrees.",
        "rotate_z" => "Euler roll in degrees.",
        "scale" => "Uniform scale of the camera rig; 1.0 is real-world size.",
        "focal" => "Focal length in millimetres. Shorter values widen the field of view.",
        "aperture" => "Film back width in millimetres. With focal length it sets the horizontal field of view.",
        "projection" => "Perspective uses the lens; Orthographic uses Ortho Height instead.",
        "ortho_height" => "Vertical world height covered by an orthographic camera.",
        "near" => "Near clip plane. Geometry closer than this is not drawn.",
        "far" => "Far clip plane. Geometry beyond this is not drawn.",
        "k1" => "First radial distortion coefficient.",
        "k2" => "Second radial distortion coefficient.",
        "k3" => "Third radial distortion coefficient.",
        "p1" => "First tangential distortion coefficient.",
        "p2" => "Second tangential distortion coefficient.",
        "cx" => "Principal point X as a fraction of image width; 0.5 is centred.",
        "cy" => "Principal point Y as a fraction of image height; 0.5 is centred.",
        "bg_enabled" => "Draw the chosen still in front of this camera in the 3D view. Available only when IMG is not connected.",
        "bg_path" => "Still image used as a backdrop. A connected IMG socket takes precedence and hides this control.",
        "bg_opacity" => "Opacity of the backdrop, from 0 (hidden) to 1 (opaque). Applies to both file and IMG backdrops.",
        "bg_distance" => "Distance of the backdrop plane in front of the lens. It affects framing, not scene geometry.",
        "fbx_unit_scale" => "Multiplier applied to FBX units when importing. The default 0.01 converts centimetres to metres.",
        _ => return None,
    })
}

fn file_in_param_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "proxy" => "Automatically build proxies for stills whose long edge is at least 4096 px, and use the selected Proxy Scale while interacting. Export always reads the original media.",
        "proxy_scale" => "Which generated proxy to read during interaction. Full disables proxy reads without deleting the files.",
        "proxy_folder" => "Optional folder for the proxy PNGs. Leave empty to write a NodaProxies folder beside the source media.",
        _ => return None,
    })
}

/// Every inspector has a single Info entry point. Long explanations live in
/// a floating window instead of being written into the Parameters panel.
fn node_info_id(node: NodeId) -> egui::Id {
    egui::Id::new(("node-info-open", node))
}

fn node_info_open(ui: &egui::Ui, node: NodeId) -> bool {
    ui.data(|data| data.get_temp::<bool>(node_info_id(node)).unwrap_or(false))
}

fn node_info_button(ui: &mut egui::Ui, node: NodeId) {
    let id = node_info_id(node);
    let mut open = ui.data(|data| data.get_temp::<bool>(id).unwrap_or(false));
    if ui
        .small_button("Info")
        .on_hover_text("Open this tool's help in a floating window")
        .clicked()
    {
        open = !open;
        ui.data_mut(|data| data.insert_temp(id, open));
    }
}

fn node_info_text(node: &Node) -> String {
    let mut text = String::from(node.kind.describe());
    text.push_str("\n\n");

    let extra = match node.kind {
        NodeKind::CameraTracker3D => concat!(
            "Track tab: Auto Track in both directions, or click the plate to add trackers. Auto Tracks and Auto Separation are controls in the Track tab's Controls section. ",
            "Camera tab: lens metadata, or Import fSpy to measure it from vanishing points on a still. ",
            "Solve tab: run Solve Camera, read the summary, prune rejected tracks. ",
            "Export tab: ground survey first, then the validation scene and the camera/point exports. Export controls unlock after a solve. ",
            "A separate Tracking 2D connected to Tracks remains supported for older projects; when present it takes precedence over the built-in points.\n\n",
            "Click the plate to add a tracker, drag a dot to move it. Auto Track seeds points then runs both directions; Track Both re-runs the round trip on the existing points. Keys go to the Timeline and the status bar reports backward/forward frames and mean round-trip error. Green, yellow and red dots show per-track relevance.\n\n",
            "Enter a known sensor width and focal length when shot metadata is available. Leave Focal Length Known off to estimate the lens from surveyed world points. Without survey points a monocular solve cannot separate focal length from scene scale, so the camera node's lens is kept as a seed.\n\n",
            "fSpy measures the lens from vanishing points on a single still. It is independent of this solve, so it works on a shot with too little parallax for the solver to separate focal length from scale.\n\n",
            "Uncheck Use to exclude a track from the next solve. Mark Ground for trackers that sit on the floor, then build survey constraints from them.\n\n",
            "Mark floor trackers in the Ground column on the Solve tab, then size the floor here. Building the survey fits Y=0 world points to those tracks and writes them into Survey Points, which turns an arbitrary-scale solve into a metric one before the exports that consume the scale. A metric solve needs at least six measured points per solve frame.\n\n",
            "The residual is judged against the Inlier Threshold: under half of it is good, under it is acceptable, above it means the solve is fitting noise. Output: Smooth Keys, Key Every N Frames, Fill Gaps and Max Jump shape the linear camera keys before they are written.\n\n",
            "Survey points use project frames; world units define shot scale; x/y are normalised image coordinates (+Y down)."
        ),
        NodeKind::Tracking2D => "Drag points in the viewer to place trackers. Pattern and Search are width × height in source pixels: drag a corner box handle to scale both axes together, or a side handle to change just that axis; the search stays larger than the pattern on both axes. Each frame is matched against the reference pattern at full resolution, searched coarse-to-fine on an image pyramid around a constant-velocity prediction, so a pan of any speed stays in the window; the peak is refined to subpixel, checked against a distinct alternative and confirmed in the previous frame. A failed match retries with a window four times wider before it is held, and the status line reports how many frames were held. Output starts on None, so tracking alone never moves the plate: Path and Steady move the image by the active track alone, Affine and Affine Steady solve the chosen Transform Model over every marker with outlier rejection, and Remove Jitter and Add Jitter work against a smoothed copy of the path. A magnified view of the active search window sits in the viewer's upper-left corner, with the pattern box and crosshair over the current frame; it follows the active track. Matchmover and Stabilizer create a keyed Transform node on the graph: X, Y, angle and X/Y scale are keyed from the track and pivoted on the reference markers; Matchmover follows the subject, Stabilizer applies the inverse to the tracked footage. The viewer draws the boxes through the same transform, so they stay on the feature whichever output you pick.",
        NodeKind::PlanarTracker => "Drag the four corners in the viewer to define the plane; they may sit outside the frame. Track builds a homography from a moving feature grid; features that leave the frame are extrapolated and excluded from the fit until they reappear, and with fewer than four visible features the fit degrades to affine, similarity or translation. Track Only keeps the image untouched and exposes the homography to Roto and Transform exports; Corner Pin, Stabilize and Translate also warp the image.",
        NodeKind::NormalMap => "Generates a normal plate for relighting. For photo-like results, feed a depth pass and set Height From to Z Pass.",
        NodeKind::Relight2D => "Select this node to drag the cyan lamp on the image border. Connect a normal plate and a depth pass for a subtle 2D relight; without them the node acts as a light-positioned exposure control.",
        NodeKind::Degrain => "Neighbouring frames are rejected when Motion Threshold is exceeded. Raise it to include more changing pixels, or lower it to protect fast motion; use Spatial Amount for remaining static noise.",
        NodeKind::ChannelsManager => "Named Output Layer extracts that EXR layer to RGBA. Unknown layers write a new sidecar. An A./B. prefix on R chooses the clip; R/G/B/A select Color.RGBA channels.",
        NodeKind::Text => "Enter starts a new line. Tokens: {tc} SMPTE, {frame} frame, {frame:04} padded. Content appends to the Text.",
        NodeKind::MultiMerge => "BG enters from the top. Each numbered FG has its own numbered Mask on the right; the matte is applied before that FG composites over the previous result with its own Blend and Opacity. There is no extra global Mask socket.",
        NodeKind::Cryptomatte => concat!(
            "Combined shows every object as a stable colour; Matte shows only the selected objects. ",
            "A new node starts in Combined so the pass is visible immediately. ",
            "Connect a FileIn EXR containing Cryptomatte passes, or set EXR Override. ",
            "Objects accepts manifest names or 8-digit hex IDs, separated by ; or ,. ",
            "Type raw hex IDs below when no manifest is present."
        ),
        NodeKind::DepthMap => "Procedural provider: dependency-free fallback. Landscape separates sky, haze and foreground; Shading works on stills; Motion uses the previous frame; Focus reads sharpness. Use Adjust Map Levels and Postprocessing to finish the matte. For photographic depth, switch Provider to ONNX with Depth Anything V2 Small. ONNX provider: set the model and runtime paths, or NODA_DEPTH_MODEL / NODA_ONNX_RUNTIME. Depth Anything V2 Small (Apache-2.0) is recommended; auto-discovery looks for depth_anything_v2_vits.onnx and other DA2 Small export names.",
        NodeKind::Grade => {
            "The All slider shifts R, G and B together; use the colour square for individual channels."
        }
        NodeKind::Model3D => concat!(
            "Scale drawer: Uniform Scale links Scale X, Y and Z. Changing one axis, or dragging one ",
            "axis handle while it is on, writes the same value to all three. The square at the 3D ",
            "gizmo pivot always scales uniformly."
        ),
        NodeKind::Card3D => concat!(
            "Size drawer: Uniform Scale links Width, Height and Scale Z. Changing one of them, or ",
            "dragging the 3D gizmo scale handle while it is on, writes the same value to all three. ",
            "Project Ratio still controls how Width follows Height when it is enabled."
        ),
        NodeKind::GridWarp => {
            "Edit the red mesh directly in the viewer. Right-click a point for expressions and wiggle controls."
        }
        NodeKind::Ramp => "Drag the green start and blue end handles in the viewer.",
        NodeKind::Retime => {
            "Drag the curve points and handles to change timing. Click the curve to add a point."
        }
        NodeKind::Roto => concat!(
            "Scroll for more layers; indented shapes inherit a shape parent and FRONT composites over BACK. ",
            "Use Add Shape to start a layer, then click in the viewer to add points. ",
            "Shift-drag to select, C for a corner, Z for a smooth point. ",
            "Drag the green point, yellow handle and red feather; Alt breaks symmetry. ",
            "Connect a clip to Source for Clone and Reveal to sample."
        ),
        NodeKind::RotoBrush => {
            "Paint definite FG/BG strokes; segmentation updates when the stroke is released."
        }
        NodeKind::Scene3D => {
            "CAM selects the lens; every other socket is an object. Wiring one adds a fresh spare automatically."
        }
        NodeKind::Switch => "Key the Input value at a frame to switch sources; it holds stepwise.",
        NodeKind::Transform => concat!(
            "Viewer gizmo: drag the centre to move, the ring to rotate and the handles to scale. ",
            "Shift gives uniform scale, Ctrl gives fine steps."
        ),
        NodeKind::VdbIn => concat!(
            "Imported VDBs carry their own units. ",
            "Keep Source Scale preserves file units and origin; Fit to Scene stores a fixed pivot from a non-empty reference frame. ",
            "Draft uses 48 steps, Final keeps source voxels and falls back to CPU if GPU reduction would be required. ",
            "Use Frame Density Peak to keep the same density normalization across the sequence."
        ),
        _ => "",
    };
    if !extra.is_empty() {
        text.push_str(extra);
        text.push_str("\n");
    }
    if node.kind.is_output() {
        text.push_str(concat!(
            "\nMovies write one file and ignore # padding; Render Range writes every frame. ",
            "Stills use #### for frame padding (#### = four digits). ",
            "Frame rate affects movie output only; still sequences ignore it. Movie formats require FFmpeg."
        ));
    }
    if node.kind.mask_slot() != usize::MAX {
        text.push_str(concat!(
            "\n\nMask: Alpha is the default channel. ",
            "Combine controls chained masks: Multiply intersects, Add unions, Subtract removes."
        ));
    }
    text.push_str(concat!(
        "\n\nExpressions: right-click a value to edit its expression, or enable ",
        "Show all parameters in the Expressions section to reach any control. ",
        "Ctrl/⌘ + Enter applies the expression editor text."
    ));
    if node.kind.supports_animation_controls() {
        text.push_str("\n\nAnimation: Loop presets replay the keyframes stored on a control; expressions can read frame, time and values from other nodes without destroying those keys.");
    }
    text
}

fn node_info_window(ui: &egui::Ui, node: &Node) {
    if !node_info_open(ui, node.id) {
        return;
    }
    let mut open = true;
    let mut close = false;
    egui::Window::new(format!("{} — Info", node.kind.display_name()))
        .id(egui::Id::new(("node-info-window", node.id)))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(460.0)
        .show(ui.ctx(), |ui| {
            ui.set_max_width(440.0);
            ui.label(
                RichText::new(node_info_text(node))
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(8.0);
            if ui.small_button("Close").clicked() {
                close = true;
            }
        });
    if !open || close {
        ui.data_mut(|data| data.insert_temp(node_info_id(node.id), false));
    }
}

/// Hover text for a parameter title. The preference lets artists turn this
/// off; the reset hint stays available either way.
fn parameter_tooltip(kind: NodeKind, p: &Param, enabled: bool) -> String {
    let mut text = if enabled {
        let specific = if kind == NodeKind::Camera3D {
            camera3d_param_help(&p.key)
        } else if kind == NodeKind::FileIn {
            file_in_param_help(&p.key)
        } else {
            None
        };
        match specific {
            Some(help) => help.to_string(),
            None => format!(
                "{} — internal key `{}`, range {} … {}",
                p.label, p.key, p.min, p.max
            ),
        }
    } else {
        String::new()
    };
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str("Click to reset to default");
    if p.is_animated() {
        text.push_str(" · this parameter has keys");
    }
    if let Some(expr) = p.expression.as_deref().filter(|s| !s.trim().is_empty()) {
        text.push_str(&format!(" · expression: {expr}"));
    }
    text
}

/// Node-wide state for the Link X/Y checkbox in the Controls header.
const LINK_XY_SCOPE: &str = "link-x-y";

/// Shared popup state for the parameter expression editor. Stored in egui temp
/// data so it survives frames without adding another field to the app model.
#[derive(Clone, Debug, Default)]
struct ExpressionEditorState {
    open: bool,
    node: Option<NodeId>,
    key: String,
    text: String,
    error: Option<String>,
    language: ExpressionLanguage,
}

fn expression_editor_id() -> egui::Id {
    egui::Id::new("noda-parameter-expression-editor")
}

fn reset_flash_id(node: NodeId, key: &str) -> egui::Id {
    egui::Id::new(("noda-parameter-reset-flash", node, key.to_string()))
}

/// Mark a parameter name as just reset and keep the UI repainting until the
/// orange flash has expired.
fn mark_reset_flash(ctx: &egui::Context, node: NodeId, key: &str) {
    ctx.data_mut(|data| {
        data.insert_temp(reset_flash_id(node, key), std::time::Instant::now());
    });
    ctx.request_repaint();
}

/// Returns 1.0 immediately after a reset and fades to 0.0.
fn reset_flash_strength(ctx: &egui::Context, node: NodeId, key: &str) -> f32 {
    let elapsed = ctx.data(|data| {
        data.get_temp::<std::time::Instant>(reset_flash_id(node, key))
            .map(|at| at.elapsed().as_secs_f32())
    });
    match elapsed {
        Some(seconds) if seconds < RESET_FLASH_SECONDS => {
            ctx.request_repaint();
            1.0 - seconds / RESET_FLASH_SECONDS
        }
        _ => 0.0,
    }
}

fn blend_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |x: u8, y: u8| -> u8 {
        ((x as f32) * (1.0 - t) + (y as f32) * t).round() as u8
    };
    Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}

/// Replace one parameter with its freshly created default. This clears keys
/// and expressions as well, so an animated or expression-driven control really
/// returns to its default value instead of being overridden a frame later.
fn reset_param(p: &mut Param, default: Option<&Param>) -> bool {
    let Some(default) = default else {
        return false;
    };
    *p = default.clone();
    true
}

/// Reset every parameter that has a freshly created default. Keys and
/// expressions go with the old value, otherwise an animated knob would snap
/// straight back to the authored key on the next frame. Parameters added
/// dynamically by a node (ContactSheet inputs, Scene sockets, Custools
/// controls) have no static default and are deliberately left untouched.
fn reset_all_params(node: &mut Node) -> bool {
    let defaults = if node.kind == NodeKind::Ofx {
        crate::ofx::default_params_for(&node.t("plugin"))
    } else {
        node.kind.default_params()
    };
    let mut changed = false;
    for p in &mut node.params {
        if let Some(default) = defaults.iter().find(|d| d.key == p.key) {
            if p.value != default.value || !p.keys.is_empty() || p.expression.is_some() {
                changed = true;
            }
            *p = default.clone();
        }
    }
    changed
}

/// Units changed by one logical pixel of slider travel, normal and Shift.
///
/// The 3D transform knobs span thousands of units, and Corner Pin's normalised
/// points used to sit on a wide -10..10 slider. egui's normal slider maps the
/// whole range across its width, so one pixel was worth far too much for a
/// point that is edited mainly on the image. A fixed units-per-pixel rate makes
/// every one of these controls predictable whatever the authored range is.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PrecisionRate {
    normal: f32,
    fine: f32,
}

fn precision_rate(kind: NodeKind, key: &str) -> Option<PrecisionRate> {
    if kind == NodeKind::CornerPin && matches!(key, "tl" | "tr" | "br" | "bl") {
        // The image gizmo is the primary control. These sliders are only for
        // nudges, so a full-width drag covers a small part of the frame.
        return Some(PrecisionRate {
            normal: 0.002,
            fine: 0.0002,
        });
    }
    if kind.category() != Category::ThreeD {
        return None;
    }
    let (normal, fine) = match key {
        "translate_x" | "translate_y" | "translate_z" => (0.25, 0.02),
        "rotate_x" | "rotate_y" | "rotate_z" => (0.25, 0.02),
        "scale" => (0.004, 0.0004),
        // Model and Card scale knobs are the ones artists nudge by eye. Their
        // authored range is 0.001..10000, so without a precision slider even
        // a short drag changes the size by an order of magnitude.
        "scale_x" | "scale_y" | "scale_z"
            if matches!(kind, NodeKind::Model3D | NodeKind::Card3D) =>
        {
            (0.001, 0.0001)
        }
        // Card Width/Height used to ride the full parameter range. Give them
        // the same gentle units-per-pixel travel as the other two axes.
        "width" | "height" if kind == NodeKind::Card3D => (0.001, 0.0001),
        "scale_x" | "scale_y" | "scale_z" => (0.004, 0.0004),
        "focal" => (0.5, 0.05),
        "aperture" | "near" | "ortho_height" => (0.05, 0.005),
        "far" => (5.0, 0.5),
        _ => return None,
    };
    Some(PrecisionRate { normal, fine })
}

/// Slider-only range. The numeric field keeps the parameter's authored hard
/// range so a user can still type values outside a narrow practical band.
fn param_slider_range(kind: NodeKind, key: &str, min: f32, max: f32) -> (f32, f32) {
    if kind == NodeKind::ContrastLum && key == "contrast" {
        (0.75, 1.25)
    } else if kind == NodeKind::Light3D && key == "intensity" {
        // Light intensity is a gain an artist rides by eye: the travel that
        // matters is 1..5, so that is the whole slider. The authored 0..100
        // range stays the field's, which keeps a typed 500 (a sun, a bounce)
        // out of the slider's reach instead of snapping it back on repaint.
        (1.0, 5.0)
    } else {
        (min, max)
    }
}

/// Slider travel for a parameter that has no bounded range at all.
///
/// Adjust HSV's Value is a multiplier — `1 + value` scales the V channel, so
/// -1 is black and 2 is a 3x boost — and it is deliberately unbounded so HDR
/// values survive. That left it with a numeric box and no slider, which reads
/// as a dead control. The window below is the useful travel; the box still
/// accepts anything outside it.
fn soft_slider_range(kind: NodeKind, key: &str) -> Option<(f32, f32)> {
    if kind == NodeKind::AdjustHSV && key == "val" {
        Some((-1.0, 2.0))
    } else {
        None
    }
}

/// Whether a numeric parameter draws a slider at all. A bounded range always
/// gets one; an unbounded parameter gets one only when it declares a window.
fn param_has_slider(kind: NodeKind, key: &str, bounded: bool) -> bool {
    if kind == NodeKind::Reformat {
        // Presets plus custom numeric fields are the whole control surface.
        // A wide 1..16384 slider made single-pixel format edits impossible.
        return false;
    }
    if kind == NodeKind::Switch && key == "which" {
        // The selector is an index, not a magnitude. With an unbounded source
        // list a slider would span an unusable range; type or key the index.
        return false;
    }
    bounded || soft_slider_range(kind, key).is_some()
}

fn xy_link_id(node: NodeId, scope: &str) -> egui::Id {
    egui::Id::new(("noda-parameter-xy-link", node, scope.to_string()))
}

fn xy_linked(ctx: &egui::Context, node: NodeId, scope: &str) -> bool {
    ctx.data(|data| {
        data.get_temp::<bool>(xy_link_id(node, scope))
            .unwrap_or(false)
    })
}

fn set_xy_linked(ctx: &egui::Context, node: NodeId, scope: &str, linked: bool) {
    ctx.data_mut(|data| data.insert_temp(xy_link_id(node, scope), linked));
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum AxisDelta {
    Float(f32),
    Int(i32),
}

/// Partner key for an axis-style parameter. This covers exact `x`/`y` pairs
/// and common suffixed pairs such as Erode's `size_x`/`size_y` and Transform's
/// `scale_x`/`scale_y`.
fn paired_axis_partner(key: &str) -> Option<String> {
    match key {
        "x" => Some("y".to_string()),
        "y" => Some("x".to_string()),
        _ => {
            if let Some(prefix) = key.strip_suffix("_x") {
                Some(format!("{prefix}_y"))
            } else if let Some(prefix) = key.strip_suffix("_y") {
                Some(format!("{prefix}_x"))
            } else {
                None
            }
        }
    }
}

/// Scope of the link toggle for a parameter. Separate pairs get separate
/// scopes, so linking Erode Size does not also link Transform Scale.
fn paired_axis_scope(node: &Node, key: &str) -> Option<String> {
    let partner = paired_axis_partner(key)?;
    if !node.params.iter().any(|p| p.key == partner) {
        return None;
    }
    if key == "x" || key == "y" {
        Some("xy".to_string())
    } else if let Some(prefix) = key.strip_suffix("_x") {
        Some(prefix.to_string())
    } else {
        key.strip_suffix("_y").map(str::to_string)
    }
}

/// 3D object placement uses independent X/Y knobs by design. Link X/Y is a 2D
/// convenience and must not appear beside Translate or Rotate on these nodes;
/// their Scale drawer gets an explicit lock instead.
fn xy_link_supported(kind: NodeKind) -> bool {
    !matches!(
        kind,
        NodeKind::Camera3D
            | NodeKind::Projector3D
            | NodeKind::Card3D
            | NodeKind::Text3D
            | NodeKind::Light3D
            | NodeKind::Model3D
            | NodeKind::Particle3D
    )
}

/// Nodes whose Scale drawer carries a persistent `lock_scale` switch.
fn node_has_scale_lock(kind: NodeKind) -> bool {
    !xy_link_supported(kind)
}

/// Whether this scalar row is guarded by the Scale lock. The number field stays
/// editable; only the slider and the 3D gizmo are inert while the lock is on.
fn scale_lock_guards(node: &Node, key: &str) -> bool {
    node_has_scale_lock(node.kind)
        && matches!(
            key,
            "scale" | "scale_x" | "scale_y" | "scale_z" | "width" | "height"
        )
}

/// Whether this node exposes any control that can be linked. Managed Roto and
/// ColorLookup parameters are hidden from the normal grid, so they do not get
/// an empty checkbox.
fn has_linkable_xy_controls(node: &Node) -> bool {
    if !xy_link_supported(node.kind)
        || matches!(node.kind, NodeKind::Roto | NodeKind::ColorLookup)
    {
        return false;
    }
    node.params.iter().any(|p| {
        matches!(p.value, Value::Vec2(_))
            || paired_axis_partner(&p.key).is_some_and(|partner| {
                node.params.iter().any(|other| other.key == partner)
            })
    })
}

/// Each drawer owns its own link state, so Translate and Scale can be linked
/// independently instead of one switch driving every pair on the node.
fn drawer_link_scope(group: &str) -> String {
    format!("drawer:{group}")
}

/// Display group of a parameter, as the drawer header spells it.
fn param_group<'a>(node: &Node, p: &'a Param) -> &'a str {
    drawer_group(node.kind, &p.key, &p.group)
}

/// Whether one drawer holds a pair that can be linked. Both halves must live in
/// the same drawer: linking Translate must never drag Scale along.
fn group_has_linkable_xy(node: &Node, group: &str) -> bool {
    if !xy_link_supported(node.kind) {
        return false;
    }
    let partner_in_group = |key: &str| {
        node.params
            .iter()
            .any(|p| p.key == key && param_group(node, p) == group)
    };
    node.params.iter().any(|p| {
        param_group(node, p) == group
            && (matches!(p.value, Value::Vec2(_))
                || paired_axis_partner(&p.key).is_some_and(|partner| partner_in_group(&partner)))
    })
}

/// Drawer groups that carry a Link X/Y toggle, in parameter order. When this is
/// empty the node keeps a single node-wide toggle in the Controls row.
fn linkable_drawer_groups(node: &Node) -> Vec<String> {
    if !node_has_drawers(node.kind)
        || matches!(node.kind, NodeKind::Roto | NodeKind::ColorLookup)
    {
        return Vec::new();
    }
    let mut groups: Vec<String> = Vec::new();
    for p in &node.params {
        let group = param_group(node, p);
        if group.is_empty() || groups.iter().any(|g| g == group) {
            continue;
        }
        if group_has_linkable_xy(node, group) {
            groups.push(group.to_string());
        }
    }
    groups
}

/// Checkbox in the same style as Bypass. `scope` keeps each drawer (or the
/// node-wide fallback) independent.
fn link_xy_checkbox(ui: &mut egui::Ui, node: NodeId, scope: &str, help: &str) {
    let mut linked = xy_linked(ui.ctx(), node, scope);
    let response = ui.checkbox(&mut linked, "Link X/Y").on_hover_text(help);
    if response.changed() {
        set_xy_linked(ui.ctx(), node, scope, linked);
    }
}

/// 3D Material drives one PBR channel per image socket. The socket sits in the
/// drawer of the parameter it replaces, so DISP lives with Displacement
/// rather than opening a group of its own.
/// Both the 2D Text node and the 3D text object use the same system font
/// catalogue: the bundled face is always available, installed faces appear
/// after the one-time background scan, and a saved selector stays stable.
fn uses_system_font_picker(kind: NodeKind, key: &str) -> bool {
    matches!(kind, NodeKind::Text | NodeKind::Text3D) && key == "font"
}

fn material_socket_for_key(key: &str) -> Option<usize> {
    match key {
        "base_color" => Some(MATERIAL_COLOR_SLOT),
        "metallic" => Some(MATERIAL_METAL_SLOT),
        "roughness" => Some(MATERIAL_ROUGH_SLOT),
        "alpha_cutoff" => Some(MATERIAL_CUTOFF_SLOT),
        "displacement_direction" => Some(MATERIAL_HEIGHT_SLOT),
        _ => None,
    }
}

/// Inspector name of a 3D Material socket. The graph caption stays uppercase
/// and short; the panel spells the channel out.
fn material_socket_label(slot: usize) -> &'static str {
    match slot {
        MATERIAL_HEIGHT_SLOT => "DISP",
        MATERIAL_COLOR_SLOT => "Color",
        MATERIAL_METAL_SLOT => "Metal",
        MATERIAL_ROUGH_SLOT => "Rough",
        MATERIAL_CUTOFF_SLOT => "A",
        _ => "Input",
    }
}

fn material_socket_help(slot: usize) -> &'static str {
    match slot {
        MATERIAL_HEIGHT_SLOT => {
            "Black-and-white plate that displaces the mesh. Scale, Midlevel and Direction above apply to it."
        }
        MATERIAL_COLOR_SLOT => "Image that drives Base Colour. The colour picker is disabled while it is connected.",
        MATERIAL_METAL_SLOT => "Image whose luminance drives Metallic. The slider is disabled while it is connected.",
        MATERIAL_ROUGH_SLOT => "Image whose luminance drives Roughness. The slider is disabled while it is connected.",
        MATERIAL_CUTOFF_SLOT => {
            "Image wired into A. Its luminance drives Alpha Cutoff, so it can punch holes in the surface."
        }
        _ => "",
    }
}

/// The value cell of an input row: a picker over the nodes that may feed this
/// socket, plus a disconnect button. Shared by the generic Inputs section and
/// the 3D Material channel rows.
fn input_socket_cell(
    ui: &mut egui::Ui,
    node_id: NodeId,
    slot: usize,
    current: Option<NodeId>,
    candidates: &[(NodeId, String)],
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        let current_name = current
            .and_then(|id| {
                candidates
                    .iter()
                    .find(|(cid, _)| *cid == id)
                    .map(|(_, n)| n.clone())
            })
            .unwrap_or_else(|| "— none —".into());
        egui::ComboBox::from_id_salt(("in", node_id, slot))
            .width(132.0)
            .selected_text(current_name)
            .show_ui(ui, |ui| {
                if ui.selectable_label(current.is_none(), "— none —").clicked() {
                    actions.push(Action::Disconnect(node_id, slot));
                }
                for (cid, name) in candidates {
                    if *cid == node_id {
                        continue;
                    }
                    if ui.selectable_label(current == Some(*cid), name).clicked() {
                        actions.push(Action::Connect(*cid, node_id, slot));
                    }
                }
            });
        if current.is_some() && ui.small_button("×").clicked() {
            actions.push(Action::Disconnect(node_id, slot));
        }
    });
}

/// One 3D Material channel row, drawn inside its drawer.
fn material_socket_row(
    ui: &mut egui::Ui,
    node: &Node,
    slot: usize,
    candidates: &[(NodeId, String)],
    actions: &mut Vec<Action>,
) {
    let current = node.inputs.get(slot).copied().flatten();
    ui.label(
        RichText::new(material_socket_label(slot))
            .size(theme::scaled(theme::PARAM_LABEL))
            .color(theme::TEXT_DIM),
    )
    .on_hover_text(material_socket_help(slot));
    input_socket_cell(ui, node.id, slot, current, candidates, actions);
    ui.end_row();
}

/// Keep an edited Vec2 component and its partner moving together. The caller
/// has already written the new value into `v[component]`; this applies the same
/// delta to the other component.
///
/// The partner is deliberately not clamped to the parameter's range: the
/// numeric boxes are unbounded, so typing 2.0 into X must move a linked Y to
/// 2.0 as well instead of leaving the pair skewed.
fn propagate_vec2_link(v: &mut [f32; 2], component: usize, before: f32) {
    let after = v[component];
    let delta = after - before;
    if delta.abs() <= f32::EPSILON || component > 1 {
        return;
    }
    let other = 1 - component;
    v[other] += delta;
}

/// Write the partner's share of a linked X/Y delta and key it when needed.
fn apply_linked_axis_delta(p: &mut Param, delta: AxisDelta, frame: i32, auto_key: bool) -> bool {
    let before = p.value.clone();
    match (before.clone(), delta) {
        (Value::Float(current), AxisDelta::Float(amount)) => {
            let bounded = p.has_bounded_range();
            let next = if bounded {
                (current + amount).clamp(p.min, p.max)
            } else {
                current + amount
            };
            if (next - current).abs() <= f32::EPSILON {
                return false;
            }
            p.value = Value::Float(next);
        }
        (Value::Int(current), AxisDelta::Int(amount)) => {
            let min = p.min.round() as i32;
            let max = p.max.round() as i32;
            let next = if min < max {
                (current as i64 + amount as i64).clamp(min as i64, max as i64) as i32
            } else {
                current.saturating_add(amount)
            };
            if next == current {
                return false;
            }
            p.value = Value::Int(next);
        }
        _ => return false,
    }
    auto_key_edit(p, frame, auto_key, &before)
}

fn axis_delta(before: &Value, after: &Value) -> Option<AxisDelta> {
    match (before, after) {
        (Value::Float(before), Value::Float(after)) => {
            let delta = after - before;
            (delta.abs() > f32::EPSILON).then_some(AxisDelta::Float(delta))
        }
        (Value::Int(before), Value::Int(after)) => {
            let delta = after - before;
            (delta != 0).then_some(AxisDelta::Int(delta))
        }
        _ => None,
    }
}

pub(crate) fn open_expression_editor(
    ui: &mut egui::Ui,
    node: NodeId,
    key: &str,
    text: &str,
    language: ExpressionLanguage,
) {
    ui.data_mut(|data| {
        data.insert_temp(
            expression_editor_id(),
            ExpressionEditorState {
                open: true,
                node: Some(node),
                key: key.to_string(),
                text: text.to_string(),
                error: None,
                language,
            },
        );
    });
}

fn save_expression_editor_state(ctx: &egui::Context, state: ExpressionEditorState) {
    ctx.data_mut(|data| data.insert_temp(expression_editor_id(), state));
}

/// Attach the Noda expression menu to a parameter value cell. All visible
/// controls get it; the Expressions section below covers hidden/managed ones.
fn attach_expression_menu(
    ui: &mut egui::Ui,
    node_id: NodeId,
    param: &mut Param,
    changed: &mut bool,
) {
    let key = param.key.clone();
    let expression = param.expression.clone().unwrap_or_default();
    let language = param.expression_language;
    let has_expression = !expression.trim().is_empty();
    ui.response().context_menu(|ui| {
        ui.set_min_width(230.0);
        if ui.button("Edit Expression…").clicked() {
            open_expression_editor(ui, node_id, &key, &expression, language);
            ui.close_menu();
        }
        if has_expression {
            ui.separator();
            ui.label(
                RichText::new(&expression)
                    .monospace()
                    .color(EXPRESSION_COLOR),
            );
            if ui.button("Clear Expression").clicked() {
                param.expression = None;
                param.expression_language = ExpressionLanguage::Native;
                *changed = true;
                ui.close_menu();
            }
        } else {
            ui.label(
                RichText::new("No expression on this control.")
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_FAINT),
            );
        }
        ui.separator();
        ui.label(
            RichText::new(format!(
                "{} expression · right-click to switch language in the editor",
                language.label()
            ))
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT),
        );
    });
}

fn append_expression_token(text: &mut String, token: &str) {
    if text.chars().last().is_some_and(|c| !c.is_whitespace()) {
        text.push(' ');
    }
    text.push_str(token);
}

#[derive(Clone, Copy)]
#[allow(dead_code)] // Wiggle/Wave remain available to legacy expression tests.
enum AnimationPreset {
    Wiggle,
    Wave,
    Time,
    Cycle,
    PingPong,
    Offset,
    Continue,
}

/// Wiggle's amount has to be in the parameter's own units. GridWarp stores
/// normalised 0..1 points, so the old generic amount of 10 threw the mesh far
/// outside the frame and made every render stall on degenerate warps.
fn wiggle_preset_amount(param: &Param) -> &'static str {
    match &param.value {
        Value::Points(_) => "0.02",
        Value::Color(_) => "0.05",
        Value::Vec2(_) if param.max - param.min <= 2.0 => "0.02",
        _ => "10",
    }
}

fn animation_preset_snippet(
    language: ExpressionLanguage,
    preset: AnimationPreset,
    param: &Param,
) -> String {
    match (language, preset) {
        (_, AnimationPreset::Time) => "time".into(),
        (_, AnimationPreset::Wiggle) => format!(
            "wiggle(3, {}, 1, 0.5)",
            wiggle_preset_amount(param)
        ),
        (_, AnimationPreset::Wave) => crate::model::node::grid_wave_expression(),
        (_, AnimationPreset::Cycle) => "loopOut(\"cycle\")".into(),
        (_, AnimationPreset::PingPong) => "loopOut(\"pingpong\")".into(),
        (_, AnimationPreset::Offset) => "loopOut(\"offset\")".into(),
        (_, AnimationPreset::Continue) => "loopOut(\"continue\")".into(),
    }
}

fn expression_value_label(value: &Value) -> String {
    match value {
        Value::Float(v) => format!("{:.4}", v),
        Value::Int(v) => format!("{}", v),
        Value::Bool(v) => format!("{}", v),
        Value::Enum(v) => format!("{}", v),
        Value::Color(c) => format!(
            "{:.3},{:.3},{:.3},{:.3}",
            c[0], c[1], c[2], c[3]
        ),
        Value::Vec2(v) => format!("{:.3},{:.3}", v[0], v[1]),
        Value::Points(p) => format!("{} point(s)", p.len()),
        Value::Text(t) => t.clone(),
    }
}

fn validate_expression_candidate(
    expr: &str,
    param: &Param,
    language: ExpressionLanguage,
    node_id: NodeId,
    project: &Project,
    frame: f32,
) -> Result<Value, String> {
    validate_expression_text(expr, language)?;
    let mut candidate = param.clone();
    candidate.expression_language = language;
    eval_expression_text(
        expr,
        &candidate,
        node_id,
        &project.graph,
        &project.format,
        frame,
    )
}

/// Draw the floating Noda expression editor. Kept at app level so it remains
/// visible while the user switches inspector tabs or checks the script console.
pub fn show_expression_editor(ctx: &egui::Context, project: &mut Project, changed: &mut bool) {
    let state_id = expression_editor_id();
    let mut state = ctx.data(|data| {
        data.get_temp::<ExpressionEditorState>(state_id)
            .unwrap_or_default()
    });
    if !state.open {
        return;
    }
    let Some(node_id) = state.node else {
        state.open = false;
        save_expression_editor_state(ctx, state);
        return;
    };
    let (title, param) = {
        let Some(node) = project.graph.node(node_id) else {
            state.open = false;
            save_expression_editor_state(ctx, state);
            return;
        };
        let Some(param) = node.param(&state.key) else {
            state.open = false;
            save_expression_editor_state(ctx, state);
            return;
        };
        (
            format!("Expression · {}.{}", node.name, param.label),
            param.clone(),
        )
    };
    let grid_points = project
        .graph
        .node(node_id)
        .is_some_and(|node| node.kind == NodeKind::GridWarp && state.key == "points");
    let frame = project.current_frame as f32;
    let preview = validate_expression_candidate(
        &state.text,
        &param,
        state.language,
        node_id,
        project,
        frame,
    );
    state.error = preview.as_ref().err().cloned();
    let preview_value = preview.ok();
    let mut open = state.open;
    let mut apply = false;
    let mut clear = false;
    let mut cancel = false;
    let current_frame = project.current_frame;

    egui::Window::new(title)
        .id(egui::Id::new((
            "noda-expression-window",
            node_id,
            state.key.clone(),
        )))
        .open(&mut open)
        .resizable(true)
        .default_size(Vec2::new(560.0, 320.0))
        .min_size(Vec2::new(380.0, 240.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&state.key)
                        .monospace()
                        .strong()
                        .color(EXPRESSION_COLOR),
                );
                ui.label(
                    RichText::new(expression_value_label(&param.value))
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_FAINT),
                );
                ui.separator();
                if ui
                    .selectable_label(
                        state.language == ExpressionLanguage::Native,
                        ExpressionLanguage::Native.label(),
                    )
                    .clicked()
                {
                    state.language = ExpressionLanguage::Native;
                    state.error = None;
                    ctx.request_repaint();
                }
                if ui
                    .selectable_label(
                        state.language == ExpressionLanguage::Python,
                        ExpressionLanguage::Python.label(),
                    )
                    .clicked()
                {
                    state.language = ExpressionLanguage::Python;
                    state.error = None;
                    ctx.request_repaint();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Copy").clicked() {
                        ctx.copy_text(state.text.clone());
                    }
                });
            });
            ui.add_space(3.0);
            let response = ui.add(
                egui::TextEdit::multiline(&mut state.text)
                    .desired_rows(10)
                    .desired_width(finite_full_width(ui))
                    .font(egui::TextStyle::Monospace)
                    .hint_text(if state.language == ExpressionLanguage::Python {
                        "math.sin(time) * 0.5 · node(\"Blur1\")[\"radius\"]"
                    } else {
                        "frame * 0.1 · clamp(value, 0, 1) · Blur1.radius"
                    }),
            );
            if response.changed() {
                state.error = None;
                ctx.request_repaint();
            }
            if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter))
                && response.has_focus()
            {
                apply = true;
            }
            ui.add_space(4.0);
            if let Some(error) = &state.error {
                ui.label(
                    RichText::new(format!("Error: {}", error))
                        .size(theme::scaled(9.5))
                        .color(theme::RED),
                );
            } else if let Some(value) = &preview_value {
                ui.label(
                    RichText::new(format!(
                        "frame {} → {}",
                        current_frame,
                        expression_value_label(value)
                    ))
                    .size(theme::scaled(9.5))
                    .color(theme::GOOD),
                );
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Insert")
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_FAINT),
                );
                let tokens: &[&str] = if state.language == ExpressionLanguage::Python {
                    &[
                        "frame", "time", "fps", "width", "height", "value", "math.sin(",
                        "wiggle(", "loopOut(", "min(", "max(", "node(\"Blur1\")[\"radius\"]",
                        "(", ",", ")",
                    ]
                } else {
                    &[
                        "frame", "time", "fps", "width", "height", "value", "sin(",
                        "wiggle(", "loopOut(", "clamp(", "lerp(", "if(", "vec(", "rgb(",
                    ]
                };
                for token in tokens {
                    if ui.small_button(*token).clicked() {
                        append_expression_token(&mut state.text, token);
                        ctx.request_repaint();
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Presets")
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_FAINT),
                );
                let presets: &[(&str, AnimationPreset, &str)] = &[
                    ("Time", AnimationPreset::Time, "Seconds on the timeline: time"),
                    ("Cycle", AnimationPreset::Cycle, "Repeat this parameter's keyframes after the last key"),
                    ("Ping-pong", AnimationPreset::PingPong, "Play the keyframes forwards then backwards"),
                    ("Offset", AnimationPreset::Offset, "Repeat the keyframes and accumulate the end-to-start delta"),
                    ("Continue", AnimationPreset::Continue, "Extend the outgoing velocity linearly"),
                ];
                for (label, preset, tooltip) in presets {
                    let response = ui.small_button(*label);
                    if response.on_hover_text(*tooltip).clicked() {
                        let mut snippet = animation_preset_snippet(state.language, *preset, &param);
                        if grid_points && matches!(*preset, AnimationPreset::Wave) {
                            // Per-point trig needs Python. Create the controls before
                            // previewing so every `thisnode[...]` reference resolves.
                            state.language = ExpressionLanguage::Python;
                            state.error = None;
                            if let Some(node) = project.graph.node_mut(node_id) {
                                if crate::model::node::ensure_grid_wave_params(node) {
                                    *changed = true;
                                }
                            }
                            snippet = crate::model::node::grid_wave_expression();
                        } else if matches!(*preset, AnimationPreset::Wiggle) && grid_points {
                            // Create the pixel control before previewing so the new
                            // `thisnode.wiggle_amount / min(width, height)` reference resolves.
                            if let Some(node) = project.graph.node_mut(node_id) {
                                if crate::model::node::ensure_grid_wiggle_amount(node) {
                                    *changed = true;
                                }
                            }
                            snippet = crate::model::node::grid_wiggle_expression(state.language);
                        }
                        state.text = snippet;
                        ctx.request_repaint();
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(preview_value.is_some(), egui::Button::new("Apply"))
                    .clicked()
                {
                    apply = true;
                }
                if ui.button("Clear").clicked() {
                    clear = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new("Ctrl/⌘ + Enter applies")
                            .size(theme::scaled(9.0))
                            .color(theme::TEXT_FAINT),
                    );
                });
            });
        });

    if cancel {
        open = false;
    }
    state.open = open;
    if apply {
        let expr = state.text.trim().to_string();
        let next = if expr.is_empty() {
            None
        } else {
            Some(expr.clone())
        };
        let check = validate_expression_candidate(
            &expr,
            &param,
            state.language,
            node_id,
            project,
            frame,
        );
        match check {
            Ok(_) => {
                if let Some(param) = project
                    .graph
                    .node_mut(node_id)
                    .and_then(|node| node.param_mut(&state.key))
                {
                    if param.expression != next || param.expression_language != state.language {
                        param.expression = next;
                        param.expression_language = state.language;
                        *changed = true;
                    }
                }
                state.open = false;
                state.error = None;
            }
            Err(error) => {
                state.error = Some(error);
                state.open = true;
                ctx.request_repaint();
            }
        }
    }
    if clear {
        if let Some(param) = project
            .graph
            .node_mut(node_id)
            .and_then(|node| node.param_mut(&state.key))
        {
            if param.expression.is_some() {
                param.expression = None;
                param.expression_language = ExpressionLanguage::Native;
                *changed = true;
            }
        }
        state.text.clear();
        state.error = None;
        state.open = false;
    }
    save_expression_editor_state(ctx, state);
}

fn draw_graduations(ui: &egui::Ui, rect: Rect) {
    let painter = ui.painter();
    let y = rect.bottom() + 1.0;
    let strip = Rect::from_min_max(
        Pos2::new(rect.left(), y),
        Pos2::new(rect.right(), y + TICK_HEIGHT),
    );
    let rounding = egui::Rounding::same(2.0);
    painter.rect_filled(strip, rounding, Color32::from_rgb(48, 48, 48));
    painter.rect_stroke(
        strip,
        rounding,
        Stroke::new(1.0_f32, Color32::from_rgb(24, 24, 24)),
    );
    let major = Color32::from_rgb(180, 180, 180);
    let minor = Color32::from_rgb(140, 140, 140);
    // The ruler line sits along the bottom edge; ticks rise into the strip.
    let base_y = strip.bottom() - 1.0;
    painter.line_segment(
        [Pos2::new(rect.left(), base_y), Pos2::new(rect.right(), base_y)],
        Stroke::new(1.0_f32, major),
    );
    for i in 0..=GRADUATIONS {
        let x = rect.left() + rect.width() * i as f32 / GRADUATIONS as f32;
        let is_major = i == 0 || i == GRADUATIONS;
        let color = if is_major { major } else { minor };
        let h = if is_major {
            TICK_HEIGHT - 2.0
        } else {
            (TICK_HEIGHT - 2.0) * 0.7
        };
        let width = if is_major { 1.5_f32 } else { 1.0_f32 };
        painter.line_segment(
            [Pos2::new(x, base_y - h), Pos2::new(x, base_y)],
            Stroke::new(width, color),
        );
    }
}

/// egui sizes a Slider from its Body text height and interaction size, which
/// are taller than the compact track we want. Override them just for the
/// widget, then restore so neighbouring widgets keep the normal metrics.
fn with_thin_slider_style<T>(
    ui: &mut egui::Ui,
    width: f32,
    add: impl FnOnce(&mut egui::Ui) -> T,
) -> T {
    let old_interact = ui.spacing().interact_size.y;
    let old_slider_width = ui.spacing().slider_width;
    let old_body = ui.style().text_styles.get(&TextStyle::Body).cloned();
    ui.spacing_mut().interact_size.y = SLIDER_HEIGHT;
    ui.spacing_mut().slider_width = width;
    ui.style_mut()
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(5.0));
    let response = add(ui);
    ui.spacing_mut().interact_size.y = old_interact;
    ui.spacing_mut().slider_width = old_slider_width;
    if let Some(font) = old_body {
        ui.style_mut().text_styles.insert(TextStyle::Body, font);
    }
    response
}

/// Reserve room for the graduation strip without advancing the row's main
/// axis: these helpers are used inside horizontal layouts and grids.
fn reserve_graduations(ui: &mut egui::Ui) {
    ui.allocate_space(Vec2::new(0.0, TICK_HEIGHT + 2.0));
}

fn grade_color_key(key: &str) -> bool {
    matches!(
        key,
        "black_point" | "white_point" | "lift" | "gain" | "multiply" | "offset" | "gamma"
    )
}

/// Neutral position of the single Grade slider. Grade only affects RGB, so
/// the stored alpha component is neither shown nor moved by the master value.
fn grade_master_value(c: &[f32; 4]) -> f32 {
    (c[0] + c[1] + c[2]) / 3.0
}

/// A drag of the master slider shifts R, G and B by the same delta. Using a
/// delta instead of assigning one value to every channel keeps the individual
/// R/G/B values authored in the colour popup meaningful.
fn apply_grade_master_delta(c: &mut [f32; 4], before: f32, after: f32, min: f32, max: f32) {
    let delta = after - before;
    if delta.abs() < 1e-9 {
        return;
    }
    for v in c.iter_mut().take(3) {
        *v = crate::util::clamp_f32(*v + delta, min, max);
    }
}

/// Display colour for the Grade swatch. Grade values are scene-linear, while
/// `Color32` is display-referred, so encode them with the same sRGB transfer
/// function as the default viewer. Otherwise a sampled midtone such as linear
/// `0.2` would be painted as `51/255` and look almost black even though the
/// viewer showed a mid-grey pixel. Out-of-range HDR numbers are clamped only
/// for this preview; the stored values are never changed.
#[allow(dead_code)]
fn grade_swatch_color(c: &[f32; 4]) -> Color32 {
    let byte = |v: f32| -> u8 {
        (crate::engine::linear_to_srgb(v).clamp(0.0, 1.0) * 255.0).round() as u8
    };
    Color32::from_rgba_unmultiplied(byte(c[0]), byte(c[1]), byte(c[2]), 255)
}

/// Stable popup identity for a colour swatch. Kept here so the regression
/// test can assert that swatches of one node never share their picker state.
fn grade_color_popup_id(node: NodeId, key: &str) -> egui::Id {
    egui::Id::new(("noda-colour-picker", node, key.to_string()))
}

/// Colour swatches that can be sampled from the viewer. Grade keeps its
/// per-channel controls; Chroma Keyer samples its key colour and Speck samples
/// the picked screen colour.
fn viewer_pickable_color(kind: NodeKind, key: &str) -> bool {
    (kind == NodeKind::Grade && grade_color_key(key))
        || (kind == NodeKind::ChromaKey && key == "key")
        || (kind == NodeKind::Speck && key == "color")
}

fn selection_tokens(text: &str) -> Vec<String> {
    text.split(|c| c == ';' || c == ',' || c == '\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn toggle_selection(text: &str, token: &str) -> String {
    let mut tokens = selection_tokens(text);
    if let Some(pos) = tokens.iter().position(|t| t == token) {
        tokens.remove(pos);
    } else {
        tokens.push(token.to_string());
    }
    tokens.join("; ")
}

fn set_node_i32(node: &mut Node, key: &str, value: i32, frame: i32, auto_key: bool) -> bool {
    if let Some(p) = node.param_mut(key) {
        if p.value == Value::Int(value) {
            return false;
        }
        let before = p.value.clone();
        p.value = Value::Int(value);
        let _ = auto_key_edit(p, frame, auto_key, &before);
        true
    } else {
        false
    }
}

/// The graph keeps authored parameter values; the inspector shows the value
/// evaluated at the current frame. Sync before editing a keyed point list so
/// adding/removing tracks doesn't transplant a stale static value.
fn sync_points_to_frame(node: &mut Node, key: &str, frame: i32) {
    if let Some(p) = node.param_mut(key) {
        if p.is_animated() {
            p.value = p.value_at(frame as f32);
        }
    }
}

fn set_node_bool(node: &mut Node, key: &str, value: bool, frame: i32, auto_key: bool) -> bool {
    if let Some(p) = node.param_mut(key) {
        if p.value == Value::Bool(value) {
            return false;
        }
        let before = p.value.clone();
        p.value = Value::Bool(value);
        let _ = auto_key_edit(p, frame, auto_key, &before);
        true
    } else {
        false
    }
}

pub(crate) fn set_node_text(node: &mut Node, key: &str, value: String, frame: i32, auto_key: bool) -> bool {
    if let Some(p) = node.param_mut(key) {
        if p.value == Value::Text(value.clone()) {
            return false;
        }
        let before = p.value.clone();
        p.value = Value::Text(value);
        let _ = auto_key_edit(p, frame, auto_key, &before);
        true
    } else {
        false
    }
}

/// Apply a detected numbered VDB series to a `VdbIn` node. Unlike FileIn, a
/// VDB volume is a scene node, so there is no image-sequence prompt here: the
/// file browser fills the sequence controls directly.
fn apply_vdb_sequence(node: &mut Node, sequence: &crate::engine::sequence::Sequence) {
    for (key, value) in [
        ("sequence", Value::Bool(true)),
        ("seq_first", Value::Int(sequence.first)),
        ("seq_last", Value::Int(sequence.last)),
        ("seq_step", Value::Int(sequence.step)),
        ("seq_start", Value::Int(0)),
    ] {
        if let Some(param) = node.param_mut(key) {
            param.value = value;
        }
    }
}

/// Resolve the chosen timeline frame, or one of the next seven if it is empty.
/// The timeline always advances by one; frame_path applies the file stride.
pub(crate) fn vdb_reference_grid(node: &Node, frame: i32) -> Option<(i32, crate::engine::scene::volume::VolumeGrid)> {
    let sequence = node.b("sequence");
    let step = node.i("seq_step").max(1);
    let mut previous = None;
    for attempt in 0..if sequence { 8 } else { 1 } {
        let candidate = frame.saturating_add(attempt);
        let path = crate::engine::scene::vdb_frame_path(
            &node.t("path"),
            sequence,
            node.i("seq_first"),
            node.i("seq_last"),
            step,
            node.i("seq_start"),
            candidate,
        );
        if previous.as_deref() == Some(path.as_str()) {
            break; // The sequence path has reached its held end frame.
        }
        previous = Some(path.clone());
        let Ok(data) = crate::engine::scene::volume::load_frame(Path::new(&path), candidate) else {
            continue;
        };
        if let Some(density) = data.grids.into_iter().find(|g| {
            g.name.eq_ignore_ascii_case(&node.t("density_grid")) && g.sampled && !g.values.is_empty()
        }) {
            return Some((candidate, density));
        }
    }
    None
}

/// True when the placement controls may be written as plain values: no
/// keyframes or expressions on Scale, Translate or Placement.
pub(crate) fn vdb_placement_editable(node: &Node) -> bool {
    ["scale", "translate_x", "translate_y", "translate_z", "vdb_placement"]
        .iter()
        .all(|key| {
            node.param(key)
                .is_some_and(|p| p.keys.is_empty() && p.expression.is_none())
        })
}

/// Target size, label and whether a Cube supplied the size for fitting a VDB
/// volume. A visible Cube in the scene wins and its size is stored on the
/// node, so the Cube can be deleted afterwards; without a Cube the stored
/// reference size (last measured Cube or the 2-unit default) is used.
pub(crate) fn vdb_fit_target(
    reference: Option<&crate::engine::scene::CubeReference>,
    stored_size: f32,
) -> (f32, String, bool) {
    use crate::engine::scene::volume::IMPORT_TARGET_SIZE;
    if let Some(cube) = reference {
        return (cube.size, cube.label(), true);
    }
    let size = if stored_size.is_finite() && stored_size > 1.0e-4 {
        stored_size
    } else {
        IMPORT_TARGET_SIZE
    };
    let label = if (size - IMPORT_TARGET_SIZE).abs() < 1.0e-4 {
        format!("default {:.2} u", IMPORT_TARGET_SIZE)
    } else {
        format!("reference {:.2} u", size)
    };
    (size, label, false)
}

pub(crate) fn apply_vdb_placement(
    node: &mut Node,
    fit: Option<(&crate::engine::scene::volume::VolumeGrid, i32)>,
    frame: i32,
    target_size: f32,
    reference_label: &str,
    remember_size: bool,
) {
    use crate::engine::scene::{volume, Vec3};
    let (mode, scale, translate, pivot, reference) = if let Some((grid, reference)) = fit {
        let (scale, translate) = volume::import_fit_to(
            &grid.transform,
            grid.bbox_min,
            grid.bbox_max,
            node.e("coordinate_system"),
            target_size,
        );
        let pivot = volume::grid_center(&grid.transform, grid.bbox_min, grid.bbox_max);
        let reference = if reference_label.is_empty() {
            format!("timeline frame {reference}")
        } else {
            format!("timeline frame {reference} · {reference_label}")
        };
        (2, scale, translate, pivot, reference)
    } else {
        (1, 1.0, Vec3::ZERO, Vec3::ZERO, String::new())
    };
    node.param_mut("vdb_placement").unwrap().value = Value::Enum(mode);
    set_node_text(node, "vdb_fit_reference", reference, frame, false);
    for (key, value) in [
        ("scale", scale), ("translate_x", translate.x), ("translate_y", translate.y),
        ("translate_z", translate.z), ("vdb_pivot_x", pivot.x), ("vdb_pivot_y", pivot.y), ("vdb_pivot_z", pivot.z),
    ] {
        set_node_float(node, key, value, frame, false);
    }
    // A Cube is only a measuring stick: keep its size on the node so later
    // fits still use the same standard once the Cube has left the scene.
    if remember_size && fit.is_some() {
        set_node_float(node, "vdb_fit_size", target_size, frame, false);
    }
}

pub(crate) fn set_node_float(node: &mut Node, key: &str, value: f32, frame: i32, auto_key: bool) -> bool {
    if let Some(p) = node.param_mut(key) {
        let value = value.clamp(p.min.max(f32::NEG_INFINITY), p.max.min(f32::INFINITY));
        if p.value == Value::Float(value) {
            return false;
        }
        let before = p.value.clone();
        p.value = Value::Float(value);
        let _ = auto_key_edit(p, frame, auto_key, &before);
        true
    } else {
        false
    }
}

fn set_node_int_value(node: &mut Node, key: &str, value: i32, frame: i32, auto_key: bool) -> bool {
    if let Some(p) = node.param_mut(key) {
        let value = value.clamp(p.min as i32, p.max as i32);
        if p.value == Value::Int(value) {
            return false;
        }
        let before = p.value.clone();
        p.value = Value::Int(value);
        let _ = auto_key_edit(p, frame, auto_key, &before);
        true
    } else {
        false
    }
}

/// Uniform Scale writes the same value to every scale control the node owns.
/// Model3D uses Scale X/Y/Z; 3D Card uses Width, Height and the depth axis.
/// `set_node_float` keeps each axis' own range and animation behaviour.
fn set_uniform_scale(node: &mut Node, value: f32, frame: i32, auto_key: bool) -> bool {
    let keys: &[&str] = if node.kind == NodeKind::Card3D {
        &["width", "height", "scale_z"]
    } else {
        &["scale_x", "scale_y", "scale_z"]
    };
    let mut changed = false;
    for key in keys {
        changed |= set_node_float(node, key, value, frame, auto_key);
    }
    changed
}

/// Capture a scale edit for Uniform Scale propagation.
///
/// The inspector applies the deferred write after the Grid borrow ends. Only
/// the row the user actually changed may supply the value: if every scale row
/// captures itself, the last unedited axis overwrites the edit and the value
/// snaps back, which looks like the scale has been locked.
fn uniform_scale_edit_value(
    key: &str,
    uniform_on: bool,
    before: &Value,
    after: &Value,
) -> Option<f32> {
    if !uniform_on || before == after {
        return None;
    }
    if !matches!(key, "scale_x" | "scale_y" | "scale_z" | "width" | "height") {
        return None;
    }
    match after {
        Value::Float(value) => Some(*value),
        _ => None,
    }
}

/// First scale control shown for a node with Uniform Scale, used when the
/// switch is turned on and the three axes need to be synchronised.
fn uniform_scale_anchor(node: &Node) -> f32 {
    if node.kind == NodeKind::Card3D {
        node.f("width")
    } else {
        node.f("scale_x")
    }
}

/// Write an edit as a key. AutoKey starts a new animation; a parameter that
/// already has keys always keeps auto-keying, even with AutoKey switched off.
/// A real value edit also releases an active expression, matching `set`.
pub(crate) fn auto_key_edit(p: &mut Param, frame: i32, auto_key: bool, before: &Value) -> bool {
    if !(p.is_animated() || auto_key) || &p.value == before {
        return false;
    }
    if p.expression.is_some() {
        p.expression = None;
        p.expression_language = ExpressionLanguage::Native;
    }
    let interp = p.key_interp_at(frame as f32);
    p.set_key(frame as f32, p.value.clone(), interp);
    true
}

/// Speck's fixed screen presets also move the Screen Colour swatch, so the
/// displayed colour matches the mode used by the keyer. Pick keeps the colour
/// the artist sampled from the viewer.
fn speck_screen_colour(index: usize) -> Option<[f32; 4]> {
    match index {
        0 => Some([0.0, 1.0, 0.0, 1.0]),
        1 => Some([0.0, 0.0, 1.0, 1.0]),
        _ => None,
    }
}

fn set_filmlook_float(node: &mut Node, key: &str, value: f32) {
    if let Some(p) = node.param_mut(key) {
        p.value = Value::Float(value);
    }
}

fn set_filmlook_int(node: &mut Node, key: &str, value: i32) {
    if let Some(p) = node.param_mut(key) {
        p.value = Value::Int(value);
    }
}

fn set_filmlook_color(node: &mut Node, key: &str, value: [f32; 4]) {
    if let Some(p) = node.param_mut(key) {
        p.value = Value::Color(value);
    }
}

/// Stock presets change the look controls but leave the LUT path and Mix alone.
fn apply_filmlook_preset(node: &mut Node, preset: usize) {
    let (grain, halo, halo_color, bleach, vignette, tint, tint_strength, dust) = match preset {
        1 => (
            0.03, 0.08, [1.0, 0.55, 0.35, 1.0], 0.0, 0.12,
            [1.0, 1.0, 1.0, 1.0], 0.0, 0.0,
        ),
        2 => (
            0.08, 0.35, [1.0, 0.28, 0.12, 1.0], 0.05, 0.25,
            [1.06, 0.98, 0.90, 1.0], 0.5, 0.0,
        ),
        3 => (
            0.06, 0.20, [0.55, 0.70, 1.0, 1.0], 0.0, 0.22,
            [0.92, 1.0, 1.08, 1.0], 0.5, 0.0,
        ),
        4 => (
            0.16, 0.05, [0.8, 0.8, 0.8, 1.0], 0.55, 0.55,
            [0.85, 0.85, 0.85, 1.0], 0.3, 0.0,
        ),
        5 => (
            0.08, 0.10, [1.0, 0.45, 0.25, 1.0], 0.70, 0.18,
            [1.0, 0.97, 0.93, 1.0], 0.25, 0.0,
        ),
        _ => (
            0.08, 0.25, [1.0, 0.28, 0.12, 1.0], 0.0, 0.25,
            [1.0, 1.0, 1.0, 1.0], 0.0, 0.0,
        ),
    };
    set_filmlook_float(node, "grain_amount", grain);
    set_filmlook_float(node, "grain_size", if preset == 4 { 1.4 } else { 1.0 });
    set_filmlook_int(node, "grain_seed", 7);
    set_filmlook_float(
        node,
        "grain_tone_response",
        if preset == 4 { 0.5 } else { 0.35 },
    );
    set_filmlook_float(node, "halation_amount", halo);
    set_filmlook_float(node, "halation_size", 12.0);
    set_filmlook_float(node, "halation_threshold", 0.65);
    set_filmlook_color(node, "halation_color", halo_color);
    set_filmlook_float(node, "bleach", bleach);
    set_filmlook_float(node, "gate_amount", 0.0);
    set_filmlook_float(node, "vignette_amount", vignette);
    set_filmlook_float(node, "vignette_size", 0.55);
    set_filmlook_float(node, "vignette_softness", 0.35);
    set_filmlook_float(node, "vignette_aspect", 1.0);
    set_filmlook_float(node, "dust_amount", dust);
    set_filmlook_color(node, "tint", tint);
    set_filmlook_float(node, "tint_strength", tint_strength);
}

fn apply_speck_screen_colour(node: &mut Node, index: usize, frame: i32, auto_key: bool) -> bool {
    let Some(rgba) = speck_screen_colour(index) else {
        return false;
    };
    let Some(param) = node.param_mut("color") else {
        return false;
    };
    let before = param.value.clone();
    if param.value.as_color() == rgba {
        return false;
    }
    param.value = Value::Color(rgba);
    let _ = auto_key_edit(param, frame, auto_key, &before);
    true
}

/// Adjacent key frames around the playhead. When the playhead is exactly on a
/// key, the previous and next keys are strict neighbours so the arrows move
/// from key to key instead of staying put.
fn key_frames_around(p: &Param, frame: i32) -> (Option<i32>, Option<i32>) {
    let f = frame as f32;
    (
        p.keys
            .iter()
            .rev()
            .find(|k| k.frame < f - 0.5)
            .map(|k| k.frame.round() as i32),
        p.keys
            .iter()
            .find(|k| k.frame > f + 0.5)
            .map(|k| k.frame.round() as i32),
    )
}

/// Keyframe square shared by the main grid, the Strength section and the
/// all-parameters list. `compact` is for dense lists; `navigation` adds the
/// `<` / `>` buttons beside animated controls.
fn show_key_square(
    ui: &mut egui::Ui,
    node_id: NodeId,
    p: &mut Param,
    frame: i32,
    actions: &mut Vec<Action>,
    changed: &mut bool,
    compact: bool,
    navigation: bool,
) {
    let animated = p.is_animated();
    let has_key = p.key_at(frame as f32).is_some();
    let (previous_key, next_key) = key_frames_around(p, frame);

    if p.value.is_animatable() {
        let size = if compact { 12.0 } else { 14.0 };
        let resp = ui
            .add(
                egui::Button::new("")
                    .frame(false)
                    .min_size(Vec2::new(size, size)),
            )
            .on_hover_text(if has_key {
                "Remove key at current frame"
            } else {
                "Set key at current frame"
            });
        let square = resp.rect.shrink2(Vec2::new(2.0, 2.0));
        let painter = ui.painter_at(square);
        if has_key {
            let fill = if resp.hovered() {
                Color32::from_rgb(150, 214, 255)
            } else {
                theme::ANIM_KEY
            };
            painter.rect_filled(square, egui::Rounding::same(1.0), fill);
        }
        let outline = if has_key {
            Color32::from_rgb(220, 240, 255)
        } else if animated {
            KEY_SQUARE_ANIMATED
        } else {
            KEY_SQUARE_IDLE
        };
        painter.rect_stroke(
            square,
            egui::Rounding::same(1.0),
            Stroke::new(1.0_f32, outline),
        );
        if resp.clicked() {
            if has_key {
                p.remove_key(frame as f32);
            } else {
                let v = p.value_at(frame as f32);
                let interp = p.key_interp_at(frame as f32);
                p.set_key(frame as f32, v, interp);
            }
            *changed = true;
        }
    }

    if navigation && animated {
        let previous = ui
            .add_enabled(
                previous_key.is_some(),
                egui::Button::new("<")
                    .frame(false)
                    .min_size(Vec2::new(13.0, 14.0)),
            )
            .on_hover_text(match previous_key {
                Some(f) => format!("Previous key: frame {}", f),
                None => "No previous key".into(),
            });
        if previous.clicked() {
            if let Some(f) = previous_key {
                actions.push(Action::GoToKey(node_id, p.key.clone(), f));
            }
        }
        let next = ui
            .add_enabled(
                next_key.is_some(),
                egui::Button::new(">")
                    .frame(false)
                    .min_size(Vec2::new(13.0, 14.0)),
            )
            .on_hover_text(match next_key {
                Some(f) => format!("Next key: frame {}", f),
                None => "No next key".into(),
            });
        if next.clicked() {
            if let Some(f) = next_key {
                actions.push(Action::GoToKey(node_id, p.key.clone(), f));
            }
        }
    }
}

/// Row used by the dedicated Strength section at the bottom of the inspector.
/// Strength is a plain float, so this mirrors the generic row's float case and
/// keeps reset, key navigation, expression editing and auto-key behaviour.
fn show_strength_row(
    ui: &mut egui::Ui,
    node_id: NodeId,
    p: &mut Param,
    default: Option<&Param>,
    actions: &mut Vec<Action>,
    frame: i32,
    auto_key: &mut bool,
    supports_keys: bool,
    changed: &mut bool,
) {
    if !matches!(p.value, Value::Float(_)) {
        return;
    }
    let mut before = p.value.clone();
    let mut animated = p.is_animated();
    let flash = reset_flash_strength(ui.ctx(), node_id, &p.key);
    let key = p.key.clone();
    let label_text = p.label.clone();

    egui::Grid::new(("strength-row", node_id))
        .num_columns(2)
        .spacing([8.0, 4.0])
        .min_col_width(64.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let base_color = if animated {
                    theme::TEXT
                } else {
                    theme::TEXT_DIM
                };
                let text_color = if flash > 0.0 {
                    blend_color(base_color, RESET_ORANGE, flash)
                } else {
                    base_color
                };
                let name_resp = ui
                    .add(
                        egui::Label::new(
                            RichText::new(&label_text)
                                .size(theme::scaled(theme::PARAM_LABEL))
                                .color(text_color),
                        )
                        .sense(egui::Sense::click()),
                    )
                    .on_hover_text(if default.is_some() {
                        "Click to reset to default"
                    } else {
                        "No default defined for this parameter"
                    });
                if name_resp.hovered() || flash > 0.0 {
                    let r = name_resp.rect;
                    ui.painter_at(r).line_segment(
                        [
                            Pos2::new(r.left(), r.bottom() - 1.0),
                            Pos2::new(r.right(), r.bottom() - 1.0),
                        ],
                        Stroke::new(1.0_f32, RESET_ORANGE),
                    );
                }
                if name_resp.clicked() && reset_param(p, default) {
                    *changed = true;
                    before = p.value.clone();
                    mark_reset_flash(ui.ctx(), node_id, &key);
                    animated = false;
                }

                if supports_keys {
                    show_key_square(
                        ui, node_id, p, frame, actions, changed, false, true,
                    );
                }

                let language = p.expression_language;
                if let Some(expr) = p
                    .expression
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
                {
                    ui.label(RichText::new("ƒ").strong().color(EXPRESSION_COLOR))
                        .on_hover_text(format!("{} expression: {}", language.label(), expr));
                }
            });

            let (min, max, step) = (p.min, p.max, p.step);
            let numeric_range = p.has_bounded_range();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Value::Float(f) = &mut p.value {
                    let drag = egui::DragValue::new(f)
                        .speed(step.max(0.0005))
                        .min_decimals(DISPLAY_DECIMALS)
                        .max_decimals(DISPLAY_DECIMALS);
                    let r = ui.add_sized([104.0, 18.0], drag);
                    if r.changed() {
                        *changed = true;
                    }
                    if numeric_range {
                        let width = (ui.available_width() - 6.0).max(72.0);
                        add_slider_f32(ui, f, min, max, width, changed);
                    }
                }
                attach_expression_menu(ui, node_id, p, changed);
            });
            ui.end_row();
        });

    if auto_key_edit(p, frame, *auto_key, &before) {
        *changed = true;
    }
}

/// egui keeps `drag_stopped` set for one frame after a drag. If the pointer
/// moves before that frame is painted, the slider can read the new hover
/// position and change the value even though the button is already released.
/// Ignore that single stale update so the handle cannot keep dragging.
fn stale_slider_edit_state(pointer_down: bool, drag_stopped: bool) -> bool {
    drag_stopped && !pointer_down
}

fn stale_slider_edit(ui: &egui::Ui, response: &egui::Response) -> bool {
    stale_slider_edit_state(
        ui.input(|i| i.pointer.primary_down()),
        response.drag_stopped(),
    )
}

/// A slider over a window for a parameter whose numeric box is unbounded.
///
/// The handle is fed a clamped copy and only writes back when the artist
/// actually moves it, so a value typed outside the window is not silently
/// pulled into it on the next repaint.
fn add_soft_slider_f32(
    ui: &mut egui::Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    width: f32,
    changed: &mut bool,
) {
    let mut shown = value.clamp(min, max);
    let before = shown;
    let mut moved = false;
    add_slider_f32(ui, &mut shown, min, max, width, &mut moved);
    if moved && (shown - before).abs() > f32::EPSILON {
        *value = shown;
        *changed = true;
    }
}

/// The hue axis as a colour strip, drawn above the Hue slider.
///
/// Left to right is the rotation the slider applies: -180° puts red on cyan,
/// the middle is no shift at all, and +180° lands on cyan again. Both ends
/// share a colour because a half turn either way is the same hue — the strip
/// shows what the control does, not an abstract colour wheel.
fn hue_gradient_strip(ui: &mut egui::Ui, width: f32) {
    let height = 9.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let mut mesh = egui::Mesh::default();
    const STOPS: usize = 32;
    for i in 0..=STOPS {
        let t = i as f32 / STOPS as f32;
        let rgb = crate::engine::ops::hsv_to_rgb(-180.0 + t * 360.0, 0.85, 1.0);
        let color = Color32::from_rgb(
            (rgb[0].clamp(0.0, 1.0) * 255.0) as u8,
            (rgb[1].clamp(0.0, 1.0) * 255.0) as u8,
            (rgb[2].clamp(0.0, 1.0) * 255.0) as u8,
        );
        let x = rect.left() + rect.width() * t;
        mesh.colored_vertex(Pos2::new(x, rect.top()), color);
        mesh.colored_vertex(Pos2::new(x, rect.bottom()), color);
    }
    for i in 0..STOPS {
        let a = (i * 2) as u32;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 2, a + 3);
    }
    painter.add(mesh);
    painter.rect_stroke(rect, 1.0, Stroke::new(0.5_f32, theme::TEXT_FAINT));
}

fn add_slider_f32(
    ui: &mut egui::Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    width: f32,
    changed: &mut bool,
) {
    let before = *value;
    let response = with_thin_slider_style(ui, width, |ui| {
        ui.add_sized(
            [width, SLIDER_HEIGHT],
            egui::Slider::new(value, min..=max)
                .show_value(false)
                .trailing_fill(true),
        )
    });
    if stale_slider_edit(ui, &response) {
        *value = before;
    } else if response.changed() {
        *changed = true;
    }
    draw_graduations(ui, response.rect);
    reserve_graduations(ui);
}

/// A slider whose travel is measured in units per pixel instead of across a
/// parameter's full range. Used for 3D transforms, where the authored range is
/// thousands of units wide and the normal slider cannot express a small move.
fn add_precision_slider_f32(
    ui: &mut egui::Ui,
    id: egui::Id,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    width: f32,
    rate: PrecisionRate,
    changed: &mut bool,
) {
    let total = Vec2::new(width, SLIDER_HEIGHT + TICK_HEIGHT + 2.0);
    let (rect, _) = ui.allocate_exact_size(total, egui::Sense::hover());
    let rail = Rect::from_min_size(rect.min, Vec2::new(width, SLIDER_HEIGHT));
    let response = ui.interact(rail, id, egui::Sense::click_and_drag());
    let fine = ui.input(|i| i.modifiers.shift);
    let units = if fine { rate.fine } else { rate.normal };
    let pointer_x = ui.input(|i| {
        i.pointer
            .interact_pos()
            .or_else(|| i.pointer.latest_pos())
            .map(|p| p.x)
    });
    let drag_key = id.with("precision-drag");
    if response.drag_started() {
        ui.data_mut(|data| {
            data.insert_temp(drag_key, (*value, pointer_x.unwrap_or(rail.center().x)));
        });
    }
    let before = *value;
    if response.dragged() {
        if let Some((start_value, start_x)) =
            ui.data(|data| data.get_temp::<(f32, f32)>(drag_key))
        {
            if let Some(x) = pointer_x {
                *value = crate::util::clamp_f32(start_value + (x - start_x) * units, min, max);
            }
        }
    } else if response.clicked() {
        // Clicking the track nudges by a window centred on the current value.
        if let Some(x) = pointer_x {
            *value = crate::util::clamp_f32(*value + (x - rail.center().x) * units, min, max);
        }
    }
    if (*value - before).abs() > f32::EPSILON {
        *changed = true;
    }

    let painter = ui.painter();
    painter.rect_filled(rail, 2.0, Color32::from_rgb(48, 48, 48));
    let span = (max - min).abs().max(1e-6);
    let t = ((*value - min) / span).clamp(0.0, 1.0);
    let filled = Rect::from_min_size(rail.min, Vec2::new(rail.width() * t, rail.height()));
    painter.rect_filled(filled, 2.0, Color32::from_rgb(92, 110, 140));
    let handle_x = rail.left() + rail.width() * t;
    painter.rect_filled(
        Rect::from_center_size(
            Pos2::new(handle_x, rail.center().y),
            Vec2::new(3.0, rail.height()),
        ),
        1.0,
        Color32::from_gray(200),
    );
    draw_graduations(ui, rail);
    let response = response.on_hover_text(format!(
        "{label}: drag to adjust · Shift for {:.0}x fine control",
        rate.normal / rate.fine.max(1e-9)
    ));
    let _ = response;
}

fn add_slider_i32(
    ui: &mut egui::Ui,
    value: &mut i32,
    min: i32,
    max: i32,
    width: f32,
    changed: &mut bool,
) {
    let before = *value;
    let response = with_thin_slider_style(ui, width, |ui| {
        ui.add_sized(
            [width, SLIDER_HEIGHT],
            egui::Slider::new(value, min..=max)
                .show_value(false)
                .trailing_fill(true),
        )
    });
    if stale_slider_edit(ui, &response) {
        *value = before;
    } else if response.changed() {
        *changed = true;
    }
    draw_graduations(ui, response.rect);
    reserve_graduations(ui);
}

fn edit_vec2_component(
    ui: &mut egui::Ui,
    slider_id: egui::Id,
    precision: Option<PrecisionRate>,
    v: &mut [f32; 2],
    component: usize,
    axis: &str,
    min: f32,
    max: f32,
    step: f32,
    numeric_range: bool,
    linked: bool,
    changed: &mut bool,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.label(
            RichText::new(axis)
                .size(theme::scaled(9.5))
                .color(theme::TEXT_FAINT),
        );
        let drag_w = 84.0;
        // A Vec2 is used both for normalised positions and for pixel sizes, so
        // the drag step and bounds come from the parameter rather than fixed.
        let before = v[component];
        let drag = egui::DragValue::new(&mut v[component]).speed(step.max(0.0005));
        if ui
            .add_sized(
                [drag_w, 18.0],
                drag.min_decimals(DISPLAY_DECIMALS)
                    .max_decimals(DISPLAY_DECIMALS),
            )
            .changed()
        {
            *changed = true;
            if linked {
                propagate_vec2_link(v, component, before);
            }
        }
        if numeric_range {
            let width = (ui.available_width() - 5.0).max(60.0);
            let before_slider = v[component];
            if let Some(rate) = precision {
                add_precision_slider_f32(
                    ui,
                    slider_id.with(component),
                    axis,
                    &mut v[component],
                    min,
                    max,
                    width,
                    rate,
                    changed,
                );
            } else {
                add_slider_f32(ui, &mut v[component], min, max, width, changed);
            }
            if linked {
                propagate_vec2_link(v, component, before_slider);
            }
        }
    });
}

const CAM_TRACKER_TABS: [&str; 4] = ["Track", "Camera", "Solve", "Export"];

/// Body text size for the 3D Camera Tracker inspector, in scaled points.
///
/// 9 pt was unreadable, so it went to 18 pt, which then read as oversized and
/// pushed the explanatory paragraphs over the whole panel. 13 pt is the
/// compromise: legible at the default scale without crowding the controls.
/// The heading sits one point above it so section titles still separate from
/// their body text. Every text element in this node reads these two constants
/// — there is no stray literal size to drift out of step.
const CAM_TRACKER_TEXT: f32 = 13.0;
const CAM_TRACKER_HEADING: f32 = 14.0;

fn camera_tracker_tab_id(node: NodeId) -> egui::Id {
    egui::Id::new(("camera_tracker_tab", node))
}

/// Whether the 3D Camera Tracker inspector shows a parameter on a given tab.
///
/// `reference` is deliberately excluded on every tab. It belongs to the 2D
/// tracker, which reads it to pick the untracked base frame; the 3D solve
/// bootstraps from its own frames and never touches it, so the control here
/// did nothing — changing it produced byte-identical solves. The parameter
/// stays in the model so existing projects keep loading.
fn camera_tracker_param_visible(key: &str, group: &str, tab: usize) -> bool {
    if key == "reference" {
        return false;
    }
    match tab {
        0 => group == "Track",
        1 => group == "Camera Info",
        2 => matches!(group, "Solve" | "Output" | "Track Filter"),
        _ => false,
    }
}

fn camera_tracker_tab(ui: &egui::Ui, node: NodeId) -> usize {
    ui.data(|data| data.get_temp::<usize>(camera_tracker_tab_id(node)))
        .unwrap_or(0)
}

fn camera_tracker_tab_bar(ui: &mut egui::Ui, node: NodeId) -> usize {
    let mut tab = camera_tracker_tab(ui, node);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(2.0, 2.0);
        for (index, label) in CAM_TRACKER_TABS.iter().enumerate() {
            if ui.selectable_label(tab == index, *label).clicked() {
                tab = index;
            }
        }
    });
    ui.data_mut(|data| data.insert_temp(camera_tracker_tab_id(node), tab));
    tab
}

const DEFORM_TABS: [&str; 4] = ["Heat", "IDistort", "Wobble", "Wave"];

fn deform_tab_id(node: NodeId) -> egui::Id {
    egui::Id::new(("deform_tab", node))
}

fn deform_tab(ui: &egui::Ui, node: &Node) -> usize {
    ui.data(|data| data.get_temp::<usize>(deform_tab_id(node.id)))
        .unwrap_or_else(|| node.e("deformer").min(DEFORM_TABS.len() - 1))
}

fn deform_tab_bar(ui: &mut egui::Ui, node: &mut Node, changed: &mut bool) -> usize {
    let mut tab = deform_tab(ui, node);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(2.0, 2.0);
        for (index, label) in DEFORM_TABS.iter().enumerate() {
            if ui.selectable_label(tab == index, *label).clicked() {
                tab = index;
                if let Some(p) = node.param_mut("deformer") {
                    p.value = Value::Float(index as f32);
                    *changed = true;
                }
            }
        }
    });
    ui.data_mut(|data| data.insert_temp(deform_tab_id(node.id), tab));
    tab
}

fn deform_param_visible(group: &str, tab: usize) -> bool {
    group.is_empty()
        || group == "Options"
        || DEFORM_TABS
            .get(tab)
            .map(|name| group == *name)
            .unwrap_or(false)
}

fn camera_tracker3d_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    actions: &mut Vec<Action>,
    camera_solve_busy: bool,
    camera_solve_progress: Option<&(String, usize, usize)>,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
    tab: usize,
    track_progress: Option<(usize, usize)>,
    tracking_id: Option<NodeId>,
) {
    match tab {
        0 => camera_tracker_track_controls(
            ui,
            node,
            actions,
            changed,
            frame,
            auto_key,
            track_progress,
            tracking_id,
        ),
        1 => camera_tracker_camera_controls(ui, node, frame, auto_key, changed),
        2 => camera_tracker_solve_controls(
            ui,
            node,
            actions,
            camera_solve_busy,
            camera_solve_progress,
            frame,
            auto_key,
            changed,
        ),
        _ => camera_tracker_export_controls(
            ui,
            node,
            actions,
            camera_solve_busy,
            frame,
            auto_key,
            changed,
        ),
    }
}

/// Track tab: one bidirectional Auto Track, an Abort and manual point edits.
/// Pattern and search controls are intentionally absent.
fn camera_tracker_track_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    actions: &mut Vec<Action>,
    changed: &mut bool,
    frame: i32,
    _auto_key: bool,
    track_progress: Option<(usize, usize)>,
    tracking_id: Option<NodeId>,
) {
    let count = node.points("points").len();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if ui
            .small_button("Auto Track")
            .on_hover_text("Detect features on this frame, then track forwards and backwards")
            .clicked()
        {
            actions.push(Action::AutoTrack(node.id));
        }
        if ui
            .small_button("Track Both")
            .on_hover_text(
                "Re-run the round trip from the current frame without re-seeding points; writes keys backwards and forwards",
            )
            .clicked()
        {
            actions.push(Action::Track(
                node.id,
                crate::engine::TrackDirection::Both,
            ));
        }
        tracker_abort_button(ui, actions, node.id, tracking_id);
        if ui
            .small_button("Reset")
            .on_hover_text("Remove track keys while keeping the current point positions")
            .clicked()
        {
            sync_points_to_frame(node, "points", frame);
            if let Some(p) = node.param_mut("points") {
                p.clear_keys();
                *changed = true;
            }
        }
        ui.label(
            RichText::new(format!("{count} tracker(s)"))
                .size(theme::scaled(CAM_TRACKER_TEXT))
                .color(theme::TEXT_FAINT),
        );
    });
    if let Some((done, total)) = track_progress {
        ui.label(
            RichText::new(format!(
                "Tracking {done}/{total} — keys are being written to the Timeline"
            ))
            .size(theme::scaled(CAM_TRACKER_HEADING))
            .color(theme::ANIM_KEY),
        );
    }
}

/// Replace the camera's transform and lens curves with FBX samples.
fn apply_fbx_camera(node: &mut Node, camera: &crate::engine::fbx::FbxCameraImport) {
    for key in [
        "translate_x",
        "translate_y",
        "translate_z",
        "rotate_x",
        "rotate_y",
        "rotate_z",
        "focal",
        "aperture",
    ] {
        if let Some(p) = node.param_mut(key) {
            p.clear_keys();
            // An expression would override the imported curve on evaluation.
            p.expression = None;
        }
    }
    for sample in &camera.samples {
        for (key, value) in [
            ("translate_x", sample.translate[0]),
            ("translate_y", sample.translate[1]),
            ("translate_z", sample.translate[2]),
            ("rotate_x", sample.rotate[0]),
            ("rotate_y", sample.rotate[1]),
            ("rotate_z", sample.rotate[2]),
            ("focal", sample.focal),
            ("aperture", sample.aperture),
        ] {
            if let Some(p) = node.param_mut(key) {
                let value = value.clamp(p.min, p.max);
                p.set_key(sample.frame as f32, Value::Float(value), Interp::Linear);
                p.value = Value::Float(value);
            }
        }
    }
}

/// 3D Camera's FBX import, promoted beside the header so it no longer hides
/// at the bottom of a long parameter list. It writes real keys onto the
/// camera's existing transform and lens channels.
fn camera3d_fbx_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    format: &Format,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    if ui
        .add(egui::Button::new("Import FBX…"))
        .on_hover_text(
            "Read cameras, focal length, film back and animation curves from an FBX exported by a 3D application. Existing transform and lens keys on this node are replaced.",
        )
        .clicked()
    {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Autodesk FBX", &["fbx"])
            .pick_file()
        {
            let unit_scale = node.f("fbx_unit_scale");
            match crate::engine::fbx::read_file(&path, format.fps, format.start, unit_scale) {
                Ok(camera) => {
                    apply_fbx_camera(node, &camera);
                    *changed |= set_node_text(node, "fbx_status", camera.summary, frame, auto_key);
                }
                Err(error) => {
                    *changed |= set_node_text(
                        node,
                        "fbx_status",
                        format!("FBX import failed: {error}"),
                        frame,
                        auto_key,
                    );
                }
            }
        }
    }
    let status = node.t("fbx_status");
    if !status.is_empty() {
        ui.label(
            RichText::new(status)
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT),
        );
    }
}

/// Camera tab: the lens, its principal point, and the fSpy import.
///
/// The import lives here rather than on Solve because what it writes — focal
/// length, principal point, and the fact that the lens is now authored — is
/// camera information. It belongs beside the fields it fills, not beside the
/// button that consumes them.
fn camera_tracker_camera_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    if ui
        .add(egui::Button::new("Import fSpy…"))
        .on_hover_text(
            "Read an fSpy project and take its focal length and principal point. The focal ratio is fixed by the field of view, so the geometry is correct even when the declared sensor width is wrong.",
        )
        .clicked()
    {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("fSpy project", &["fspy"])
            .pick_file()
        {
            let sensor = node.f("aperture");
            match crate::engine::fspy::read_file(&path, sensor) {
                Ok(camera) => {
                    // The focal ratio is fixed by the field of view, so the
                    // geometry lands correctly whatever sensor width the node
                    // currently declares.
                    *changed |= set_node_bool(node, "focal_known", true, frame, auto_key);
                    *changed |= set_node_float(node, "focal", camera.focal_mm, frame, auto_key);
                    *changed |=
                        set_node_float(node, "cx", camera.principal_point.0, frame, auto_key);
                    *changed |=
                        set_node_float(node, "cy", camera.principal_point.1, frame, auto_key);
                    // Mark the lens as authored right away: the solve readout
                    // shows `focal_estimated` until the source says otherwise,
                    // which would hide the imported value until the next solve.
                    *changed |=
                        set_node_text(node, "focal_source", "authored".to_string(), frame, auto_key);
                    *changed |= set_node_text(
                        node,
                        "solve_status",
                        format!("{} · re-solve to apply", camera.summary()),
                        frame,
                        auto_key,
                    );
                }
                Err(error) => {
                    *changed |= set_node_text(
                        node,
                        "solve_status",
                        format!("fSpy import failed: {error}"),
                        frame,
                        auto_key,
                    );
                }
            }
        }
    }
}

/// Export tab: ground survey first, then the scene and file exports.
///
/// The ground survey is the step that makes the solved shot metric, so it
/// comes before the exports that consume it — building a validation scene or
/// writing a COLMAP folder from an arbitrary-scale solve is not useful.
fn camera_tracker_export_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    actions: &mut Vec<Action>,
    camera_solve_busy: bool,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    camera_tracker_ground_controls(ui, node, frame, auto_key, changed);
    ui.separator();
    let has_solve = !node.t("solve_data").trim().is_empty();
    let enabled = !camera_solve_busy && has_solve;
    if ui
        .add_enabled(
            enabled,
            egui::Button::new("Build Validation Scene").small(),
        )
        .on_hover_text(
            "Create a 3D Scene with the solved camera, a reference cube and a Scanline Render",
        )
        .clicked()
    {
        actions.push(Action::BuildSolveValidationScene(node.id));
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 2.0);
        if ui
            .add_enabled(enabled, egui::Button::new("Export CSV").small())
            .on_hover_text("Write the solved camera channels to a CSV table")
            .clicked()
        {
            actions.push(Action::ExportCameraSolve(node.id, CameraExportKind::Csv));
        }
        if ui
            .add_enabled(enabled, egui::Button::new("Export Points").small())
            .on_hover_text("Write the triangulated point cloud with its source tracker points")
            .clicked()
        {
            actions.push(Action::ExportCameraSolve(node.id, CameraExportKind::PointsCsv));
        }
        if ui
            .add_enabled(enabled, egui::Button::new("Export Blender").small())
            .on_hover_text("Write a Blender Python script that rebuilds the solved camera")
            .clicked()
        {
            actions.push(Action::ExportCameraSolve(node.id, CameraExportKind::Blender));
        }
        if ui
            .add_enabled(enabled, egui::Button::new("Export COLMAP").small())
            .on_hover_text("Write cameras.txt, images.txt and points3D.txt into a folder")
            .clicked()
        {
            actions.push(Action::ExportCameraSolve(node.id, CameraExportKind::Colmap));
        }
        if !has_solve {
            ui.label(
                RichText::new("Exports unavailable.")
                    .size(theme::scaled(CAM_TRACKER_TEXT))
                    .color(theme::TEXT_FAINT),
            );
        }
    });
}

fn camera_tracker_track_table(
    ui: &mut egui::Ui,
    node: &mut Node,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    let Some(data) = crate::engine::tracking3d_export::decode_solve_data(&node.t("solve_data"))
    else {
        ui.label(
            RichText::new("No solve data.")
                .size(theme::scaled(CAM_TRACKER_TEXT))
                .color(theme::TEXT_FAINT),
        );
        return;
    };
    // Quality is judged against the solve's own inlier gate rather than a fixed
    // 0.1 px ideal: a track the solver already accepts is not "rejected", and
    // labelling all of them so made the table useless on real footage.
    let threshold = node.f("threshold_px").max(0.1);
    let solved_tracks = node.i("track_count").max(0) as usize;
    let width = data
        .points
        .iter()
        .map(|p| p.track + 1)
        .max()
        .unwrap_or(0)
        .max(solved_tracks);
    let verdicts = crate::engine::tracking3d_solve::classify_tracks(&data, width, threshold);
    let rejected = crate::engine::tracking3d_solve::rejected_track_ids(&data, width, threshold);
    let mut prune = false;
    let mut excluded =
        crate::engine::tracking3d_solve::decode_track_indices(&node.t("track_exclusions"))
            .unwrap_or_default();
    let mut ground =
        crate::engine::tracking3d_solve::decode_track_indices(&node.t("ground_tracks"))
            .unwrap_or_default();
    ui.collapsing(
        RichText::new(format!(
            "Track Quality · {} solved point(s) · {} rejected",
            data.points.len(),
            rejected.len()
        ))
        .size(theme::scaled(CAM_TRACKER_HEADING)),
        |ui| {
            if !rejected.is_empty() {
                let label = format!("Remove {} Rejected Track(s)", rejected.len());
                if ui
                    .add(egui::Button::new(label).small())
                    .on_hover_text(
                        "Delete the tracks this solve could not place, could not support with an inlier, or whose RMS is above the Inlier Threshold. The point curve is rewritten and the stale solve table is cleared, so re-solve afterwards.",
                    )
                    .clicked()
                {
                    prune = true;
                }
            }
            // The table reads at the node's body size like everything else, so
            // the header row and the cells cannot drift apart.
            let cell = |text: String| RichText::new(text).size(theme::scaled(CAM_TRACKER_TEXT));
            egui::ScrollArea::both()
                .max_height(240.0)
                .show(ui, |ui| {
                    egui::Grid::new(("camera-tracker-track-table", node.id))
                        .num_columns(7)
                        .striped(true)
                        .show(ui, |ui| {
                            ui.label(cell("Use".into()).strong());
                            ui.label(cell("Track".into()).strong());
                            ui.label(cell("Source".into()).strong());
                            ui.label(cell("RMS".into()).strong());
                            ui.label(cell("Validity".into()).strong());
                            ui.label(cell("Obs".into()).strong());
                            ui.label(cell("Ground".into()).strong());
                            ui.end_row();
                            for point in &data.points {
                                let mut use_track = !excluded.contains(&point.track);
                                if ui.checkbox(&mut use_track, "").clicked() {
                                    if use_track {
                                        excluded.retain(|id| *id != point.track);
                                    } else {
                                        excluded.push(point.track);
                                    }
                                    *changed |= set_node_text(
                                        node,
                                        "track_exclusions",
                                        crate::engine::tracking3d_solve::encode_track_indices(
                                            &excluded,
                                        ),
                                        frame,
                                        auto_key,
                                    );
                                }
                                ui.label(cell(format!("{}", point.track)));
                                ui.label(cell(match (point.node, point.point) {
                                    (Some(id), Some(index)) => format!("{id} · {index}"),
                                    (Some(id), None) => format!("{id}"),
                                    _ => "own".to_string(),
                                }));
                                let rms = point.rms_px.unwrap_or(f32::INFINITY);
                                ui.label(cell(if rms.is_finite() {
                                    format!("{rms:.4}")
                                } else {
                                    "—".to_string()
                                }));
                                let (validity, colour) = match verdicts
                                    .get(point.track)
                                    .copied()
                                    .flatten()
                                {
                                    Some(crate::engine::tracking3d_solve::TrackRejection::NoPoint) => {
                                        ("no 3D", theme::TEXT_FAINT)
                                    }
                                    Some(crate::engine::tracking3d_solve::TrackRejection::NoInlier) => {
                                        ("no inlier", Color32::from_rgb(235, 120, 120))
                                    }
                                    Some(
                                        crate::engine::tracking3d_solve::TrackRejection::AboveThreshold,
                                    ) => ("reject", Color32::from_rgb(235, 120, 120)),
                                    None if rms < threshold * 0.5 => {
                                        ("good", Color32::from_rgb(120, 210, 150))
                                    }
                                    None => ("weak", Color32::from_rgb(235, 165, 80)),
                                };
                                ui.label(cell(validity.to_string()).color(colour));
                                ui.label(cell(format!("{}", point.observations.len())));
                                let mut is_ground = ground.contains(&point.track);
                                if ui.checkbox(&mut is_ground, "").clicked() {
                                    if is_ground {
                                        ground.push(point.track);
                                    } else {
                                        ground.retain(|id| *id != point.track);
                                    }
                                    *changed |= set_node_text(
                                        node,
                                        "ground_tracks",
                                        crate::engine::tracking3d_solve::encode_track_indices(
                                            &ground,
                                        ),
                                        frame,
                                        auto_key,
                                    );
                                }
                                ui.end_row();
                            }
                        });
                });
        },
    );
    // Apply the prune only after the table has finished borrowing `node`, and
    // once per click: the rewrite deletes slots, so the rows above are stale
    // from this point on and the next frame redraws from the cleared snapshot.
    if prune {
        match crate::engine::tracking3d_solve::prune_rejected_tracks(node) {
            Ok(report) if report.removed > 0 => *changed = true,
            Ok(_) => {}
            Err(error) => {
                *changed |= set_node_text(node, "solve_status", error, frame, auto_key);
            }
        }
    }
}

fn camera_tracker_ground_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    ui.label(
        RichText::new("Ground Survey")
            .size(theme::scaled(CAM_TRACKER_HEADING))
            .strong()
            .color(theme::TEXT_DIM),
    );
    let mut width = node.f("ground_width");
    let mut depth = node.f("ground_depth");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new("Width").size(theme::scaled(CAM_TRACKER_TEXT)));
        if ui
            .add(
                egui::DragValue::new(&mut width)
                    .speed(0.5)
                    .range(0.1..=100000.0)
                    .suffix(" u"),
            )
            .changed()
        {
            *changed |= set_node_float(node, "ground_width", width, frame, auto_key);
        }
        ui.label(RichText::new("Depth").size(theme::scaled(CAM_TRACKER_TEXT)));
        if ui
            .add(
                egui::DragValue::new(&mut depth)
                    .speed(0.5)
                    .range(0.1..=100000.0)
                    .suffix(" u"),
            )
            .changed()
        {
            *changed |= set_node_float(node, "ground_depth", depth, frame, auto_key);
        }
    });
    if ui
        .add(egui::Button::new("Build Ground Survey"))
        .on_hover_text("Fit Y=0 world coordinates to the marked ground trackers and write them into Survey Points")
        .clicked()
    {
        let selected =
            crate::engine::tracking3d_solve::decode_track_indices(&node.t("ground_tracks"))
                .unwrap_or_default();
        let result = crate::engine::tracking3d_export::decode_solve_data(&node.t("solve_data"))
            .ok_or_else(|| "solve the camera before building a ground survey".to_string())
            .and_then(|data| {
                crate::engine::tracking3d_solve::build_ground_survey(
                    &data, &selected, width, depth,
                )
            });
        match result {
            Ok((json, status)) => {
                *changed |= set_node_text(node, "survey_points", json, frame, auto_key);
                *changed |= set_node_text(node, "ground_status", status, frame, auto_key);
            }
            Err(err) => {
                *changed |= set_node_text(node, "ground_status", err, frame, auto_key);
            }
        }
    }
    let status = node.t("ground_status");
    if !status.trim().is_empty() {
        ui.label(
            RichText::new(status)
                .size(theme::scaled(CAM_TRACKER_TEXT))
                .color(theme::TEXT_FAINT),
        );
    }
}

fn camera_tracker_solve_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    actions: &mut Vec<Action>,
    camera_solve_busy: bool,
    camera_solve_progress: Option<&(String, usize, usize)>,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        // One button widget at one source location: swapping between two
        // `small_button()` call sites changed the egui widget id while the
        // pointer was still over it, which made hit-testing panic.
        let label = if camera_solve_busy {
            "Cancel Solve"
        } else {
            "Solve Camera"
        };
        let button = ui.add(egui::Button::new(label).small());
        if button.clicked() {
            if camera_solve_busy {
                actions.push(Action::CancelCameraSolve);
            } else {
                actions.push(Action::SolveCameraTracker(node.id));
            }
        }
        if !camera_solve_busy {
            button.on_hover_text(
                "Run the camera solve in the background and write keyed motion onto the CAM target",
            );
        }
        if camera_solve_busy {
            ui.label(
                RichText::new("solving…")
                    .size(theme::scaled(CAM_TRACKER_TEXT))
                    .color(theme::TEXT_FAINT),
            );
        }
        ui.label(
            RichText::new("Tracks → CAM")
                .size(theme::scaled(CAM_TRACKER_TEXT))
                .color(theme::TEXT_FAINT),
        );
    });
    if let Some((stage, done, total)) = camera_solve_progress {
        let fraction = if *total > 0 {
            (*done as f32 / *total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        ui.label(
            RichText::new(format!("CAMERA Solving · {stage} · {done}/{total}"))
                .size(theme::scaled(CAM_TRACKER_HEADING))
                .color(Color32::from_rgb(120, 215, 230)),
        );
        ui.add(
            egui::ProgressBar::new(fraction)
                .desired_width(finite_full_width(ui))
                .text(format!("{stage}")),
        );
    }

    ui.label(
        RichText::new("Solve Summary")
            .size(theme::scaled(CAM_TRACKER_HEADING))
            .strong()
            .color(theme::TEXT_DIM),
    );
    let rms = node.f("rms_error_px");
    let has_solve = !node.t("solve_data").trim().is_empty();
    // Judge the residual against the solve's own inlier gate, not a fixed
    // 0.1 px ideal. A 1080p shot solves at roughly 1 px, so the old band
    // labelled every genuine solve "too high, refine the tracks" and carried
    // no information — the same mistake the per-track table used to make.
    let gate = node.f("threshold_px").max(0.1);
    let band = if !has_solve {
        ("not solved yet", theme::TEXT_FAINT)
    } else if rms <= 0.0 {
        ("no residual recorded", theme::TEXT_FAINT)
    } else if rms < gate * 0.5 {
        (
            "good — under half the inlier threshold",
            Color32::from_rgb(120, 210, 150),
        )
    } else if rms < gate {
        (
            "acceptable — inside the inlier threshold",
            Color32::from_rgb(235, 165, 80),
        )
    } else {
        (
            "poor — above the inlier threshold",
            Color32::from_rgb(235, 120, 120),
        )
    };
    ui.label(
        RichText::new(format!("Average Solve Error: {:.4} px — {}", rms, band.0))
            .size(theme::scaled(CAM_TRACKER_TEXT))
            .color(band.1),
    );
    let source = node.t("focal_source");
    let authored = source == "authored";
    let focal = if authored {
        node.f("focal")
    } else {
        node.f("focal_estimated")
    };
    let source_label = if source.trim().is_empty() { "estimated" } else { &source };
    ui.label(
        RichText::new(format!(
            "Focal Length: {:.1} mm ({source_label})",
            focal
        ))
        .size(theme::scaled(CAM_TRACKER_TEXT))
        .color(theme::TEXT_DIM),
    );
    ui.label(
        RichText::new(format!(
            "Frames {} · Tracks {} · Inliers {} · Rejected {} · {}",
            node.i("solved_frames"),
            node.i("track_count"),
            node.i("inliers"),
            node.i("rejected"),
            if node.b("survey_anchored") {
                "METRIC · survey anchored"
            } else {
                "ARBITRARY SCALE"
            }
        ))
        .size(theme::scaled(CAM_TRACKER_TEXT))
        .color(theme::TEXT_FAINT),
    );
    let status = node.t("solve_status");
    if !status.trim().is_empty() {
        ui.label(
            RichText::new(status)
                .size(theme::scaled(CAM_TRACKER_TEXT))
                .color(theme::TEXT_FAINT),
        );
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if ui
            .add_enabled(
                !camera_solve_busy,
                egui::Button::new("Re-solve With Track Table").small(),
            )
            .on_hover_text("Re-solve after applying Use/Exclude, short-track and error filters; 2D tracking is not repeated")
            .clicked()
        {
            actions.push(Action::SolveCameraTracker(node.id));
        }
        let removed = node.i("filtered_tracks");
        if removed > 0 {
            ui.label(
                RichText::new(format!("{removed} track(s) removed by filters"))
                    .size(theme::scaled(CAM_TRACKER_TEXT))
                    .color(Color32::from_rgb(230, 160, 80)),
            );
        }
    });

    ui.separator();
    camera_tracker_track_table(ui, node, frame, auto_key, changed);

    ui.label(
        RichText::new("Survey Points (JSON)")
            .size(theme::scaled(CAM_TRACKER_HEADING))
            .strong()
            .color(theme::TEXT_DIM),
    );
    let mut survey_json = node.t("survey_points");
    let survey_edit = ui.add(
        egui::TextEdit::multiline(&mut survey_json)
            .desired_rows(4)
            .desired_width(finite_full_width(ui))
            .font(TextStyle::Monospace)
            .hint_text("[]"),
    );
    if survey_edit.changed() {
        *changed |= set_node_text(node, "survey_points", survey_json, frame, auto_key);
    }
    match crate::engine::tracking3d_solve::decode_survey_entries(&node.t("survey_points")) {
        Ok(entries) if entries.is_empty() => {
            ui.label(
                RichText::new("No survey constraints.")
                    .size(theme::scaled(CAM_TRACKER_TEXT))
                    .color(theme::TEXT_FAINT),
            );
        }
        Ok(entries) => {
            ui.label(
                RichText::new(format!("{} survey point(s)", entries.len()))
                .size(theme::scaled(CAM_TRACKER_TEXT))
                .color(theme::TEXT_FAINT),
            );
        }
        Err(err) => {
            ui.label(
                RichText::new(err)
                    .size(theme::scaled(CAM_TRACKER_TEXT))
                    .color(Color32::from_rgb(235, 120, 120)),
            );
        }
    }

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 2.0);
        ui.label(
            RichText::new(format!("frames {}", node.i("solved_frames")))
                .size(theme::scaled(CAM_TRACKER_TEXT))
                .color(theme::TEXT_FAINT),
        );
        ui.label(
            RichText::new(format!("inliers {}", node.i("inliers")))
                .size(theme::scaled(CAM_TRACKER_TEXT))
                .color(theme::TEXT_FAINT),
        );
        ui.label(
            RichText::new(format!("rejected {}", node.i("rejected")))
                .size(theme::scaled(CAM_TRACKER_TEXT))
                .color(theme::TEXT_FAINT),
        );
        ui.label(
            RichText::new(format!("RMS {:.2} px", node.f("rms_error_px")))
                .size(theme::scaled(CAM_TRACKER_TEXT))
                .color(theme::TEXT_FAINT),
        );
    });
}

/// True when the selected tracker owns the running 2D analysis.
fn tracker_abort_enabled(node_id: NodeId, tracking_id: Option<NodeId>) -> bool {
    tracking_id == Some(node_id)
}

/// The inspector counterpart of the viewer's tracking Cancel button.
/// The same action cancels Auto Track and one-/both-direction tracking.
fn tracker_abort_button(
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    node_id: NodeId,
    tracking_id: Option<NodeId>,
) -> egui::Response {
    let enabled = tracker_abort_enabled(node_id, tracking_id);
    let response = ui
        .add_enabled(enabled, egui::Button::new("Abort").small())
        .on_hover_text(if enabled {
            "Cancel the running 2D analysis (Auto Track, Both or one direction)"
        } else {
            "No 2D analysis is running for this tracker"
        });
    if response.clicked() {
        actions.push(Action::CancelTrack);
    }
    response
}

fn tracker_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    actions: &mut Vec<Action>,
    changed: &mut bool,
    frame: i32,
    auto_key: bool,
    planar: bool,
    tracking_id: Option<NodeId>,
) {
    use crate::engine::TrackDirection;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if ui
            .small_button("◀ Track")
            .on_hover_text("Track backwards from the current frame")
            .clicked()
        {
            actions.push(Action::Track(node.id, TrackDirection::Backward));
        }
        if ui
            .small_button("Track ▶")
            .on_hover_text("Track forwards from the current frame")
            .clicked()
        {
            actions.push(Action::Track(node.id, TrackDirection::Forward));
        }
        if ui
            .small_button("Both")
            .on_hover_text("Track backwards and forwards from the current frame")
            .clicked()
        {
            actions.push(Action::Track(node.id, TrackDirection::Both));
        }
        if !planar
            && ui
                .small_button("Auto Track")
                .on_hover_text("Detect Auto Tracks image features, then track in both directions")
                .clicked()
        {
            actions.push(Action::AutoTrack(node.id));
        }
        tracker_abort_button(ui, actions, node.id, tracking_id);
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if ui
            .small_button("Set Ref")
            .on_hover_text("Use the current frame as the untracked reference")
            .clicked()
        {
            *changed |= set_node_i32(node, "reference", frame, frame, auto_key);
        }
        if ui
            .small_button("Clear Keys")
            .on_hover_text("Remove all track keys, keeping the current point positions")
            .clicked()
        {
            sync_points_to_frame(node, "points", frame);
            if let Some(p) = node.param_mut("points") {
                p.clear_keys();
                *changed = true;
            }
        }
        if planar {
            if ui.small_button("Reset Corners").clicked() {
                let before = node.param("points").map(|p| p.value.clone());
                node.set_points(
                    "points",
                    vec![
                        MaskPoint::new([0.25, 0.25], 0.0),
                        MaskPoint::new([0.75, 0.25], 0.0),
                        MaskPoint::new([0.75, 0.75], 0.0),
                        MaskPoint::new([0.25, 0.75], 0.0),
                    ],
                );
                if let (Some(before), Some(p)) = (before, node.param_mut("points")) {
                    if p.value != before {
                        *changed = true;
                    }
                    *changed |= auto_key_edit(p, frame, auto_key, &before);
                }
            }
        } else {
            sync_points_to_frame(node, "points", frame);
            if ui.small_button("+ Track").clicked() {
                let before = node.param("points").map(|p| p.value.clone());
                if let Some(p) = node.param_mut("points") {
                    if let Value::Points(points) = &mut p.value {
                        points.push(MaskPoint::new([0.5, 0.5], 0.0));
                        *changed = true;
                    }
                }
                if let (Some(before), Some(p)) = (before, node.param_mut("points")) {
                    *changed |= auto_key_edit(p, frame, auto_key, &before);
                }
            }
            if ui.small_button("− Track").clicked() {
                let before = node.param("points").map(|p| p.value.clone());
                let mut removed = false;
                if let Some(p) = node.param_mut("points") {
                    if let Value::Points(points) = &mut p.value {
                        if points.len() > 1 {
                            points.pop();
                            *changed = true;
                            removed = true;
                        }
                    }
                }
                if removed {
                    if let (Some(before), Some(p)) = (before, node.param_mut("points")) {
                        *changed |= auto_key_edit(p, frame, auto_key, &before);
                    }
                }
            }
        }
    });

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if ui
            .small_button("Matchmover")
            .on_hover_text("Create a Transform node keyed to follow the subject")
            .clicked()
        {
            actions.push(Action::TrackTransformNode(
                node.id,
                crate::engine::TrackExportKind::MatchMove,
            ));
        }
        if ui
            .small_button("Stabilizer")
            .on_hover_text(
                "Create a Transform node keyed to hold the subject still (two track points are needed for rotation/scale)",
            )
            .clicked()
        {
            actions.push(Action::TrackTransformNode(
                node.id,
                crate::engine::TrackExportKind::Stabilize,
            ));
        }
    });

    if !planar {
        sync_points_to_frame(node, "points", frame);
        let active = node.i("track").max(0) as usize;
        let points = node.points("points");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(3.0, 2.0);
            for (i, point) in points.iter().enumerate() {
                if ui
                    .selectable_label(active == i, format!("track{}", i + 1))
                    .on_hover_text(format!(
                        "x {:.4}  y {:.4}  confidence {:.2} at frame {}",
                        point.pos[0], point.pos[1], point.track_confidence, frame
                    ))
                    .clicked()
                {
                    *changed |= set_node_i32(node, "track", i as i32, frame, auto_key);
                }
            }
        });
        if let Some(point) = points.get(active) {
            ui.label(
                RichText::new(format!(
                    "track{}  x {:.4}  y {:.4}  confidence {:.2}",
                    active + 1,
                    point.pos[0],
                    point.pos[1],
                    point.track_confidence
                ))
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT),
            );
        }
    }
}

/// Shared node-parameter preset menu. Presets are scoped by node class and
/// stored in the user's preferences so they survive a restart.
fn node_preset_menu(
    ui: &mut egui::Ui,
    node_id: NodeId,
    kind: &str,
    preferences: &Preferences,
    actions: &mut Vec<Action>,
) {
    let name_id = egui::Id::new(("node-preset-name", node_id));
    let mut name = ui
        .data(|data| data.get_temp::<String>(name_id))
        .unwrap_or_default();
    ui.menu_button("Presets", |ui| {
        ui.set_min_width(190.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut name).hint_text("preset name"));
            if ui.small_button("Save").clicked() && !name.trim().is_empty() {
                actions.push(Action::SaveNodePreset(node_id, name.trim().to_string()));
                name.clear();
                ui.close_menu();
            }
        });
        ui.separator();
        let presets = preferences.presets_for(kind);
        if presets.is_empty() {
            ui.label(
                RichText::new("no saved preset for this node")
                    .weak()
                    .small(),
            );
        }
        for preset in presets {
            ui.horizontal(|ui| {
                if ui.small_button(&preset.name).clicked() {
                    actions.push(Action::LoadNodePreset(node_id, preset.name.clone()));
                    ui.close_menu();
                }
                if ui
                    .small_button("×")
                    .on_hover_text("Delete this preset")
                    .clicked()
                {
                    actions.push(Action::DeleteNodePreset(
                        kind.to_string(),
                        preset.name.clone(),
                    ));
                }
            });
        }
    });
    ui.data_mut(|data| data.insert_temp(name_id, name));
}

/// Below this width the node title and the action row no longer fit on one
/// line without clipping each other, so the header is drawn as two rows.
const PARAM_HEADER_WRAP_WIDTH: f32 = 620.0;

fn param_header_should_wrap(available_width: f32) -> bool {
    available_width < PARAM_HEADER_WRAP_WIDTH
}

fn param_rename_id(node_id: NodeId) -> egui::Id {
    egui::Id::new(("param_node_name", node_id))
}

/// Decide which draft name should be committed. Both the canvas rename editor
/// and the inspector editor use Enter, focus loss and Escape with the same
/// meaning; the Action is still routed through the app layer so expression
/// references and duplicate names are handled in one place.
fn param_rename_commit(
    draft: &str,
    current: &str,
    enter: bool,
    lost_focus: bool,
    escape: bool,
) -> Option<String> {
    if escape {
        return None;
    }
    if !enter && !lost_focus {
        return None;
    }
    let requested = draft.trim();
    if requested == current {
        None
    } else {
        Some(requested.to_string())
    }
}

/// Editable node-name field shared by every inspector header. Its text is kept
/// in egui temp state so a canvas rename or a uniquified duplicate name is
/// picked up on the next frame, while an active edit keeps its draft.
fn param_node_name_field(ui: &mut egui::Ui, node: &mut Node, actions: &mut Vec<Action>) {
    let id = param_rename_id(node.id);
    let current = node.name.clone();
    let focused = ui.memory(|m| m.has_focus(id));
    let mut draft = ui
        .data(|data| data.get_temp::<String>(id))
        .unwrap_or_else(|| current.clone());
    if !focused && draft != current {
        draft = current.clone();
    }

    let response = ui.add(
        egui::TextEdit::singleline(&mut draft)
            .id(id)
            .desired_width(theme::scaled(132.0))
            .hint_text("Node name")
            .font(egui::TextStyle::Button),
    );
    let response = response.on_hover_text(
        "Node name. Press Enter or click away to rename; duplicate names get a numeric suffix. Escape cancels.",
    );
    ui.data_mut(|data| data.insert_temp(id, draft.clone()));

    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let lost_focus = response.lost_focus();
    if escape {
        ui.data_mut(|data| data.insert_temp(id, current));
        return;
    }
    if let Some(requested) = param_rename_commit(&draft, &current, enter, lost_focus, escape) {
        actions.push(Action::RenameNode(node.id, requested.clone()));
        ui.data_mut(|data| data.insert_temp(id, requested));
    }
}

/// Render actions for an output node. Kept separate from the widgets so the
/// target can be validated without driving an egui frame: both buttons must
/// act on the FileOut currently shown in the inspector, never on a different
/// output node found elsewhere in the graph.
fn file_out_render_action(node: &Node, range: bool) -> Option<Action> {
    if !node.kind.is_output() {
        return None;
    }
    Some(if range {
        Action::RenderRange(Some(node.id))
    } else {
        Action::RenderNode(node.id)
    })
}

/// Shared action row used by both the wide and narrow inspector headers.
fn param_header_actions(
    ui: &mut egui::Ui,
    node: &mut Node,
    actions: &mut Vec<Action>,
    preferences: &Preferences,
    changed: &mut bool,
    frame: i32,
    auto_key: &mut bool,
    viewer_is: bool,
) {
    let kind_class = NodePreset::scope(node);
    node_info_button(ui, node.id);
    // A FileOut is the only node whose whole job is to write something, so it
    // gets the render trigger here instead of only in the Render menu. The
    // buttons come first: they are what the artist opens this node to do.
    if node.kind.is_output() {
        if ui
            .add(egui::Button::new("Render"))
            .on_hover_text("Write this FileOut's current frame in its selected format; movie formats get a numbered single-frame file so the range movie is not overwritten")
            .clicked()
        {
            if let Some(action) = file_out_render_action(node, false) {
                actions.push(action);
            }
        }
        if ui
            .add(egui::Button::new("Range").small())
            .on_hover_text("Write the Timeline in/out selection from this FileOut")
            .clicked()
        {
            if let Some(action) = file_out_render_action(node, true) {
                actions.push(action);
            }
        }
    }
    node_preset_menu(ui, node.id, &kind_class, preferences, actions);
    if ui
        .small_button("Reset")
        .on_hover_text("Reset every parameter of this node to its default in one click")
        .clicked()
    {
        if reset_all_params(node) {
            *changed = true;
            for p in &node.params {
                mark_reset_flash(ui.ctx(), node.id, &p.key);
            }
        }
    }
    if node.kind.supports_animation_controls() {
        if ui
            .small_button("Clear Keys")
            .on_hover_text("Remove every key from this node; expressions are kept")
            .clicked()
        {
            for p in &mut node.params {
                if !p.keys.is_empty() {
                    p.clear_keys();
                    *changed = true;
                }
            }
        }
        if ui
            .small_button("Key All")
            .on_hover_text("Set a key on every parameter of this node at the current frame")
            .clicked()
        {
            let f = frame as f32;
            for p in &mut node.params {
                let value = p.value_at(f);
                let interp = p.key_interp_at(f);
                p.set_key(f, value, interp);
                *changed = true;
            }
        }
        if ui
            .selectable_label(
                *auto_key,
                RichText::new("AutoKey").color(if *auto_key {
                    theme::ANIM_KEY
                } else {
                    theme::TEXT_DIM
                }),
            )
            .on_hover_text("Key every edited animatable parameter at the current frame")
            .clicked()
        {
            *auto_key = !*auto_key;
        }
    }
    if node.kind.offers_viewer_action()
        && ui
            .selectable_label(viewer_is, "Viewer")
            .on_hover_text("Send this node to the active Viewer")
            .clicked()
    {
        actions.push(Action::SendToViewer(node.id));
    }
    if node.kind == NodeKind::Backdrop {
        let mut closed = node.collapsed;
        if ui
            .checkbox(&mut closed, "Group")
            .on_hover_text("Close this Backdrop into a single group node (G_)")
            .changed()
        {
            actions.push(Action::SetBackdropCollapsed(node.id, closed));
        }
    } else if node.kind.shows_source_thumbnail() {
        let mut folded = node.preview_collapsed;
        if ui
            .checkbox(&mut folded, "Preview")
            .on_hover_text("Show or hide this source's thumbnail in the Node Graph")
            .changed()
        {
            actions.push(Action::SetPreviewCollapsed(node.id, folded));
        }
    }
    if ui.checkbox(&mut node.bypass, "Bypass").changed() {
        *changed = true;
    }
}

pub fn show(
    ui: &mut egui::Ui,
    node: &mut Node,
    format: &Format,
    candidates: &[(NodeId, String)],
    viewer_is: bool,
    camera_img_source: Option<&str>,
    actions: &mut Vec<Action>,
    channels: &[String],
    b_channels: &[String],
    crypto_sets: &[CryptomatteSet],
    frame: i32,
    auto_key: &mut bool,
    expr_values: &HashMap<String, Value>,
    camera_solve_busy: bool,
    camera_solve_progress: Option<&(String, usize, usize)>,
    track_progress: Option<(usize, usize)>,
    tracking_id: Option<NodeId>,
    colour: &crate::engine::ocio::ColourSettings,
    // Last VDB render note from the renderer log, shown in the VDB panel.
    vdb_status: Option<&str>,
    // Visible Model3D Cube used to size imported VDB volumes.
    vdb_fit_reference: Option<&crate::engine::scene::CubeReference>,
    preferences: &mut Preferences,
) -> bool {
    let mut changed = false;
    let mut presets_dirty = false;
    // Keyed and expression-driven values are authored per frame. Sync every
    // parameter here, not just the ones drawn in the grid, so hidden controls
    // (output fps, mask modes, ColorLookup curve JSON, OFX selectors) read and
    // edit the same value the renderer sees.
    for p in &mut node.params {
        if p.is_animated() || p.expression.is_some() {
            p.value = expr_values
                .get(&p.key)
                .cloned()
                .unwrap_or_else(|| p.value_at(frame as f32));
        }
    }
    let ofx_descriptor = if node.kind == NodeKind::Ofx {
        let id = node.t("plugin");
        if id.trim().is_empty() {
            None
        } else {
            Some(crate::ofx::plugin_descriptor(&id))
        }
    } else {
        None
    };
    let ofx_buttons: HashSet<String> = ofx_descriptor
        .as_ref()
        .and_then(|d| d.as_ref().ok())
        .map(|d| {
            let id = node.t("plugin");
            d.params
                .iter()
                .filter(|p| crate::ofx::is_push_button(&id, &p.name))
                .map(|p| format!("{}{}", crate::ofx::OFX_PARAM_PREFIX, p.name))
                .collect()
        })
        .unwrap_or_default();
    let class_label = ofx_descriptor
        .as_ref()
        .and_then(|d| d.as_ref().ok())
        .map(|d| d.label.clone())
        .unwrap_or_else(|| node.kind.display_name().to_string());
    let output_format = if node.kind.is_output() {
        crate::engine::output::OutputFormat::from_index(node.e("format"))
    } else {
        crate::engine::output::OutputFormat::Png8
    };

    // ---- header --------------------------------------------------------
    // A narrow inspector previously drew the node title and the action row in
    // the same horizontal layout. egui shrank the labels until "Camera
    // Tracker..." and "AutoKey/Key All..." overlapped. Split them into two
    // rows once the panel can no longer hold both groups.
    if param_header_should_wrap(ui.available_width()) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            param_node_name_field(ui, node, actions);
            ui.label(
                RichText::new(class_label.clone())
                    .size(theme::scaled(9.5))
                    .color(theme::TEXT_FAINT),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            param_header_actions(
                ui,
                node,
                actions,
                &*preferences,
                &mut changed,
                frame,
                auto_key,
                viewer_is,
            );
        });
    } else {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            param_node_name_field(ui, node, actions);
            ui.label(
                RichText::new(class_label)
                    .size(theme::scaled(9.5))
                    .color(theme::TEXT_FAINT),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                param_header_actions(
                    ui,
                    node,
                    actions,
                    &*preferences,
                    &mut changed,
                    frame,
                    auto_key,
                    viewer_is,
                );
            });
        });
    }

    node_info_window(ui, node);

    if node.kind == NodeKind::Camera3D {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            camera3d_fbx_controls(ui, node, format, frame, *auto_key, &mut changed);
        });
    }

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());

            // The unified camera tracker is a four-tab tool. Tabs filter the
            // parameter grid below and the custom controls further down.
            let cam_tab = if node.kind == NodeKind::CameraTracker3D {
                camera_tracker_tab_bar(ui, node.id)
            } else {
                0
            };
            let deformer_tab = if node.kind == NodeKind::Deform {
                deform_tab_bar(ui, node, &mut changed)
            } else {
                0
            };

            // ---- parameters --------------------------------------------
            let node_id = node.id;
            // Node-wide fallback for nodes whose linkable pairs are not inside
            // a drawer (Corner Pin's corners, for instance).
            let node_wide_link = xy_linked(ui.ctx(), node_id, LINK_XY_SCOPE);
            ui.horizontal(|ui| {
                theme::section_label(ui, "Controls");
                if has_linkable_xy_controls(node) && linkable_drawer_groups(node).is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        link_xy_checkbox(
                            ui,
                            node_id,
                            LINK_XY_SCOPE,
                            "Move X and Y controls together on this node",
                        );
                    });
                }
            });
            if node.kind == NodeKind::ColorLookup {
                color_lookup::show(ui, node, &mut changed, frame, *auto_key);
            }
            if node.kind == NodeKind::Retime {
                crate::ui::retime::show(ui, node, &mut changed);
            }
            if node.kind == NodeKind::Roto {
                roto::show(ui, node, format, &mut changed, frame, *auto_key);
            }
            if node.kind == NodeKind::RotoBrush {
                crate::ui::roto_brush::show(ui, node, frame, *auto_key, &mut changed);
            }
            if node.kind == NodeKind::Custools {
                let path = node.t("custools_file");
                if !path.trim().is_empty() {
                    if let Ok(def) = crate::model::custools::CustoolDefinition::load(Path::new(&path))
                    {
                        crate::model::custools::apply_definition(node, &def, &path);
                    }
                }
                let name = node.t("custools_name");
                let description = node.t("custools_description");
                if !name.trim().is_empty() {
                    theme::section_label(ui, &name);
                }
                if !description.trim().is_empty() {
                    ui.label(
                        RichText::new(description)
                            .size(theme::scaled(9.0))
                            .color(theme::TEXT_DIM),
                    );
                }
            }
            let mut last_group = String::new();
            if node.kind == NodeKind::VdbIn {
                crate::ui::vdb::inspector(
                    ui,
                    node,
                    frame,
                    auto_key,
                    &mut changed,
                    vdb_status,
                    vdb_fit_reference,
                );
            }
            // Set GBA From R and linked X/Y partner edits are applied after the
            // grid borrow ends.
            let mut gba_update: Option<[String; 3]> = None;
            let mut speck_screen: Option<usize> = None;
            let mut linked_axis_delta: Option<(String, AxisDelta)> = None;
            let mut custool_reload: Option<String> = None;
            // The Intensity lock toggle lives inside the Intensity row, so its
            // new state is applied once the grid borrow ends.
            let mut intensity_lock: Option<bool> = None;
            // The Scale lock lives in its drawer header, so its new state is
            // applied once the grid borrow ends, like the intensity lock.
            let mut scale_lock: Option<bool> = None;
            // Model3D and 3D Card: the Uniform Scale switch and a deferred
            // scale value so all three axes can be written after the grid borrow.
            let mut uniform_scale_toggle: Option<bool> = None;
            let mut uniform_scale_value: Option<f32> = None;
            let defaults = if node.kind == NodeKind::Ofx {
                crate::ofx::default_params_for(&node.t("plugin"))
            } else {
                node.kind.default_params()
            };
            // VdbIn sequence detection cannot mutate the node while `p` is
            // borrowed for the parameter row, so defer it past the grid.
            let mut vdb_sequence_to_apply: Option<crate::engine::sequence::Sequence> = None;
            let mut vdb_single_file = false;
            let mut vdb_fit_on_import = false;
            // OFX push buttons call into the plugin with a snapshot because the
            // parameter grid holds a mutable borrow of `node` while it draws.
            let ofx_node_snapshot = node.clone();
            let mut ofx_action_error: Option<String> = None;
            // Reformat's preset writes Width/Height after the grid borrow ends;
            // editing either numeric field switches the menu back to Custom.
            let mut reformat_preset: Option<usize> = None;
            let mut reformat_size_edited = false;
            egui::Grid::new(("params", node.id))
                .num_columns(2)
                .spacing([8.0, 4.0])
                .min_col_width(64.0)
                .show(ui, |ui| {
                    for i in 0..node.params.len() {
                        if node.kind == NodeKind::CameraTracker3D {
                            let group = node.params[i].group.as_str();
                            let key = node.params[i].key.as_str();
                            if !camera_tracker_param_visible(key, group, cam_tab) {
                                continue;
                            }
                        }
                        if node.kind == NodeKind::VdbIn {
                            let key = node.params[i].key.as_str();
                            if matches!(
                                key,
                                "density_grid"
                                    | "emission_grid"
                                    | "temperature_grid"
                                    | "red_grid"
                                    | "green_grid"
                                    | "blue_grid"
                            ) || key.starts_with("vdb_pivot_")
                                || key == "vdb_fit_reference"
                                || (key == "vdb_density_reference" && node.e("vdb_density_mode") != 1)
                                || (key == "volume_steps" && node.e("vdb_quality") != 0)
                            {
                                continue;
                            }
                        }
                        if node.kind == NodeKind::Deform
                            && !deform_param_visible(&node.params[i].group, deformer_tab)
                        {
                            continue;
                        }
                        let link_gba = node.b("set_gba_from_r");
                        // A locked Intensity slider is inert; its number field
                        // stays editable so the lock only guards against drags.
            let intensity_locked = node.b("intensity_lock");
            let key = node.params[i].key.clone();
            let intensity_row = node.kind == NodeKind::Light3D && key == "intensity";
            let scale_slider_locked = node.b("lock_scale") && scale_lock_guards(node, &key);
                        // A 3D Material channel fed by an image greys its own
                        // control out: the plate owns that channel.
                        let channel_source = if node.kind == NodeKind::Material3D {
                            material_socket_for_key(&key)
                                .and_then(|slot| node.inputs.get(slot).copied().flatten())
                        } else {
                            None
                        };
                        let axis_scope = paired_axis_scope(node, &key);
                        let drawers = node_has_drawers(node.kind);
                        // A drawer that owns a linkable pair carries its own Link
                        // X/Y toggle, so Translate and Scale link separately.
                        let group_link_scope = if drawers {
                            let group = drawer_group(node.kind, &key, &node.params[i].group);
                            (!group.is_empty() && group_has_linkable_xy(node, group))
                                .then(|| drawer_link_scope(group))
                        } else {
                            None
                        };
                        let depth_provider = if node.kind == NodeKind::DepthMap {
                            crate::engine::depth_map::provider_for(node)
                        } else {
                            0
                        };
                        let depth_levels_off = node.kind == NodeKind::DepthMap && !node.b("adjust_levels");
                        let depth_finesse_off =
                            node.kind == NodeKind::DepthMap && !node.b("postprocessing");
                        let scale_lock_present = node.param("lock_scale").is_some();
                        let scale_lock_value = node.b("lock_scale");
                        let uniform_scale_present = matches!(
                            node.kind,
                            NodeKind::Model3D | NodeKind::Card3D
                        ) && node.param("uniform_scale").is_some();
                        let uniform_scale_on = node.b("uniform_scale");
                        let primitive_is_file = node.kind != NodeKind::Model3D
                            || crate::engine::scene::Primitive::from_index(node.e("primitive"))
                                .is_file();
                        if multimerge_param_hidden(node, &key) {
                            continue;
                        }
                        let p = &mut node.params[i];
                        if node.kind == NodeKind::Model3D
                            && ((primitive_is_file
                                && matches!(p.key.as_str(), "primitive_size" | "primitive_detail"))
                                || (!primitive_is_file && p.key == "model_path"))
                        {
                            continue;
                        }
                        if node.kind == NodeKind::DepthMap
                            && ((depth_provider == crate::engine::depth_map::DEPTH_PROVIDER_PROCEDURAL
                                && matches!(p.key.as_str(), "model" | "runtime" | "size"))
                                || (depth_provider == crate::engine::depth_map::DEPTH_PROVIDER_ONNX
                                    && matches!(p.key.as_str(), "method" | "detail"))
                                || (depth_levels_off
                                    && matches!(p.key.as_str(), "near_limit" | "gamma"))
                                || (depth_finesse_off
                                    && matches!(p.key.as_str(), "edge_blur" | "contract_expand")))
                        {
                            continue;
                        }
                        if (node.kind == NodeKind::Roto
                            && crate::engine::roto::is_managed_param(&p.key))
                            || (node.kind == NodeKind::RotoBrush
                                && crate::engine::roto_brush::is_managed_param(&p.key))
                            || (node.kind == NodeKind::ColorLookup && p.key != "strength")
                            || (p.key == "fps" && node.kind.is_output())
                            || (p.key == "channel" && node.kind == NodeKind::FileIn)
                            || (node.kind == NodeKind::ChannelsManager
                                && matches!(p.key.as_str(), "exr_layer" | "exr_input"))
                            || (p.key == "points"
                                && matches!(
                                    node.kind,
                                    NodeKind::Tracking2D
                                        | NodeKind::PlanarTracker
                                        | NodeKind::GridWarp
                                        | NodeKind::CameraTracker3D
                                ))
                            || (node.kind == NodeKind::Retime && p.key == "warp")
                            || (node.kind == NodeKind::CameraTracker3D
                                && matches!(
                                    p.key.as_str(),
                                    "survey_points"
                                        | "ground_tracks"
                                        | "ground_width"
                                        | "ground_depth"
                                        | "ground_status"
                                        | "track_exclusions"
                                        | "solve_status"
                                        | "solved_frames"
                                        | "inliers"
                                        | "rejected"
                                        | "rms_error_px"
                                        | "survey_anchored"
                                        | "solve_overlay"
                                        | "solve_data"
                                ))
                            || (node.kind == NodeKind::Camera3D && p.key == "fbx_status")
                            || (node.kind == NodeKind::Camera3D
                                && camera_img_source.is_some()
                                && matches!(p.key.as_str(), "bg_path" | "bg_enabled"))
                            || matches!(
                                p.key.as_str(),
                                "plugin"
                                    | "mask_channel"
                                    | "mask_invert"
                                    | "mask_combine"
                                    | "strength"
                                    | "custools_name"
                                    | "custools_description"
                                    // Drawn as a compact toggle inside the
                                    // Intensity row, not as a row of its own.
                                    | "intensity_lock"
                                    // Drawn in the Scale/Size drawer header.
                                    | "lock_scale"
                                    // Model3D-only companion to Lock Scale.
                                    | "uniform_scale"
                            )
                        {
                            continue;
                        }
                        let is_path = param_is_path(node.kind, &p.key);
                        let is_exr_layer = p.key == "exr_layer";
                        let drawers = node_has_drawers(node.kind);
                        let display_group = drawer_group(node.kind, &p.key, &p.group);
                        let mut group_open = true;
                        if display_group != last_group {
                            last_group = display_group.to_string();
                            if drawers && !display_group.is_empty() {
                                group_open = drawer_group_open(ui, node_id, display_group);
                                let mut toggled = false;
                                // Keep the drawer title and every header toggle
                                // in one Grid cell. Adding them as separate cells
                                // wrapped Uniform Scale onto the next row, so it
                                // no longer sat beside Lock Scale.
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    let (icon_rect, icon_resp) = ui.allocate_exact_size(
                                        egui::Vec2::new(9.0, 9.0),
                                        egui::Sense::click(),
                                    );
                                    paint_drawer_triangle(ui, icon_rect, group_open);
                                    let label_resp = ui.add(
                                        egui::Label::new(
                                            RichText::new(display_group)
                                                .size(theme::scaled(theme::DRAWER_TITLE))
                                                .color(theme::TEXT_FAINT)
                                                .strong(),
                                        )
                                        .sense(egui::Sense::click()),
                                    );
                                    toggled = icon_resp.clicked() || label_resp.clicked();
                                    if preferences.param_tooltips {
                                        let help = if node.kind == NodeKind::Camera3D
                                            && display_group == "Backdrop"
                                        {
                                            if let Some(source) = camera_img_source {
                                                format!(
                                                    "Backdrop is driven by IMG ({source}). Disconnect that socket to load a still in Parameters. Opacity and Plate Distance still apply."
                                                )
                                            } else {
                                                drawer_group_help(display_group)
                                            }
                                        } else {
                                            drawer_group_help(display_group)
                                        };
                                        icon_resp.on_hover_text(help.clone());
                                        label_resp.on_hover_text(help);
                                    }
                                    if let Some(scope) = group_link_scope.as_deref() {
                                        let mut linked = xy_linked(ui.ctx(), node_id, scope);
                                        let help =
                                            format!("Move {} X and Y together", display_group);
                                        if ui
                                            .checkbox(&mut linked, "Link X/Y")
                                            .on_hover_text(help)
                                            .changed()
                                        {
                                            set_xy_linked(ui.ctx(), node_id, scope, linked);
                                        }
                                    }
                                    // Scale lock and Uniform Scale are both
                                    // header controls: Lock Scale guards the
                                    // slider and gizmo, Uniform Scale links the
                                    // three scale axes. They stay adjacent.
                                    if node_has_scale_lock(node.kind)
                                        && scale_lock_present
                                        && matches!(display_group, "Scale" | "Size")
                                    {
                                        let mut locked = scale_lock_value;
                                        if ui
                                            .checkbox(&mut locked, "Lock Scale")
                                            .on_hover_text(
                                                "Lock the scale slider and the 3D gizmo \
                                                 against accidental drags. Number \
                                                 fields stay editable.",
                                            )
                                            .changed()
                                        {
                                            scale_lock = Some(locked);
                                        }
                                    }
                                    if uniform_scale_present
                                        && matches!(display_group, "Scale" | "Size")
                                    {
                                        let mut unified = uniform_scale_on;
                                        let help = if node.kind == NodeKind::Card3D {
                                            "Link Width, Height and Scale Z. Changing one changes all three."
                                        } else {
                                            "Link Scale X, Y and Z. Changing one axis changes all three."
                                        };
                                        if ui
                                            .checkbox(&mut unified, "Uniform Scale")
                                            .on_hover_text(help)
                                            .changed()
                                        {
                                            uniform_scale_toggle = Some(unified);
                                        }
                                    }
                                });
                                if toggled {
                                    group_open = !group_open;
                                    set_drawer_group_open(ui, node_id, display_group, group_open);
                                }
                                ui.end_row();
                            } else if !last_group.is_empty() {
                                ui.label(
                                    RichText::new(&last_group)
                                        .size(theme::scaled(theme::DRAWER_TITLE))
                                        .color(theme::TEXT_FAINT)
                                        .strong(),
                                );
                                ui.end_row();
                            }
                        } else if drawers && !display_group.is_empty() {
                            group_open = drawer_group_open(ui, node_id, display_group);
                        }
                        if drawers && !display_group.is_empty() && !group_open {
                            continue;
                        }
                        let link_xy = match group_link_scope.as_deref() {
                            Some(scope) => xy_linked(ui.ctx(), node_id, scope),
                            None => node_wide_link,
                        };
                        // The name is also the reset control. Clicking it
                        // replaces the whole parameter with its default, which
                        // clears animation and expressions along with the value.
                        let mut animated = p.is_animated();
                        let vec2_link = link_xy && matches!(&p.value, Value::Vec2(_));
                        let axis_link = link_xy && axis_scope.is_some();
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            let label_text = p.label.clone();
                            let key = p.key.clone();
                            let default_param = defaults.iter().find(|d| d.key == key).cloned();
                            let flash = reset_flash_strength(ui.ctx(), node_id, &key);
                            let base_color = if animated {
                                theme::TEXT
                            } else {
                                theme::TEXT_DIM
                            };
                            let text_color = if flash > 0.0 {
                                blend_color(base_color, RESET_ORANGE, flash)
                            } else {
                                base_color
                            };
                            let mut hover_text = parameter_tooltip(
                                node.kind,
                                p,
                                preferences.param_tooltips,
                            );
                            if let Some(src) = channel_source {
                                let name = candidates
                                    .iter()
                                    .find(|(cid, _)| *cid == src)
                                    .map(|(_, n)| n.as_str())
                                    .unwrap_or("a connected image");
                                hover_text.push_str(&format!(
                                    "\nDriven by {name}: this control is disabled."
                                ));
                            }
                            let name_resp = ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(&label_text)
                                            .size(theme::scaled(theme::PARAM_LABEL))
                                            .color(text_color),
                                    )
                                    .sense(egui::Sense::click()),
                                )
                                .on_hover_text(hover_text);
                            if name_resp.hovered() || flash > 0.0 {
                                let r = name_resp.rect;
                                ui.painter_at(r).line_segment(
                                    [
                                        Pos2::new(r.left(), r.bottom() - 1.0),
                                        Pos2::new(r.right(), r.bottom() - 1.0),
                                    ],
                                    Stroke::new(1.0_f32, RESET_ORANGE),
                                );
                            }
                            if name_resp.clicked() && reset_param(p, default_param.as_ref()) {
                                changed = true;
                                mark_reset_flash(ui.ctx(), node_id, &key);
                                animated = false;
                            }
                            if node.kind.supports_animation_controls() {
                                show_key_square(
                                    ui,
                                    node.id,
                                    p,
                                    frame,
                                    actions,
                                    &mut changed,
                                    false,
                                    true,
                                );
                            }
                            let expression_language = p.expression_language;
                            if let Some(expr) = p
                                .expression
                                .as_deref()
                                .filter(|text| !text.trim().is_empty())
                            {
                                ui.label(
                                    RichText::new("ƒ")
                                        .strong()
                                        .color(EXPRESSION_COLOR),
                                )
                                .on_hover_text(format!(
                                    "{} expression: {}",
                                    expression_language.label(),
                                    expr
                                ));
                            }
                        });
                        let (min, max, step) = (p.min, p.max, p.step);
                        let authored_slider = param_slider_range(node.kind, &p.key, min, max);
                        // A narrower slider is a travel window, not a hard
                        // limit on the value: ContrastLum's slider stays around
                        // 1.0 while the numeric field still accepts 2.0. egui's
                        // Slider clamps the value it is given on every repaint,
                        // so these cases must drive a clamped *copy* instead.
                        let narrow_slider =
                            authored_slider.0 > min || authored_slider.1 < max;
                        // A parameter can also carry a slider without a bounded
                        // range: Adjust HSV's Value is an unbounded multiplier.
                        let soft_range = soft_slider_range(node.kind, &p.key);
                        let has_slider = param_has_slider(node.kind, &p.key, p.has_bounded_range());
                        let (slider_min, slider_max) =
                            soft_range.unwrap_or(authored_slider);
                        let numeric_range = p.has_bounded_range();
                        let value_before = p.value.clone();
                        let fine_modifier = ui.input(|i| i.modifiers.shift);
                        let precision = precision_rate(node.kind, &p.key);
                        let hue_strip = node.kind == NodeKind::AdjustHSV && p.key == "hue";
                        let mut seed_points_key = false;
                        // A wired image owns its channel: the control below is
                        // greyed out and cannot be edited.
                        ui.add_enabled_ui(channel_source.is_none(), |ui| {
                            match &mut p.value {
                                Value::Float(f) if ofx_buttons.contains(&p.key) => {
                                    let response = ui.add_sized(
                                        [160.0, 18.0],
                                        egui::Button::new(p.label.clone()),
                                    );
                                    if response
                                        .on_hover_text("Trigger this OpenFX plugin action")
                                        .clicked()
                                    {
                                        if let Err(e) = crate::ofx::press_push_button(
                                            &ofx_node_snapshot,
                                            &p.key,
                                            frame,
                                        ) {
                                            ofx_action_error = Some(e);
                                        }
                                    }
                                    let _ = f;
                                }
                                Value::Float(f) => {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        let drag_w = 104.0;
                                        let speed = precision.map_or(step.max(0.0005), |rate| {
                                            if fine_modifier { rate.fine } else { rate.normal }
                                        });
                                        // Deliberately unbounded: the slider expresses
                                        // the useful travel, but an artist must be able
                                        // to type a value past it without the field
                                        // snapping back. The drag speed is unchanged.
                                        let drag = egui::DragValue::new(f)
                                            .speed(speed)
                                            .min_decimals(DISPLAY_DECIMALS)
                                            .max_decimals(DISPLAY_DECIMALS);
                                        let r = ui.add_sized([drag_w, 18.0], drag);
                                        if r.changed() {
                                            changed = true;
                                        }
                                        // The Intensity row carries its lock
                                        // toggle beside the slider, so the
                                        // slider gives up that much width. In a
                                        // pane too narrow for the word, the
                                        // toggle falls back to a bare box with
                                        // the same tooltip.
                                        let room = ui.available_width();
                                        let compact_lock = intensity_row && room < 240.0;
                                        let lock_w = if intensity_row {
                                            if compact_lock { 24.0 } else { 52.0 }
                                        } else {
                                            0.0
                                        };
                                        if has_slider {
                                            let width =
                                                (ui.available_width() - 6.0 - lock_w).max(72.0);
                                            if hue_strip {
                                                // The strip sits directly above the
                                                // slider it annotates, in the column
                                                // the drag box leaves free.
                                                ui.vertical(|ui| {
                                                    hue_gradient_strip(ui, width);
                                                    add_slider_f32(
                                                        ui,
                                                        f,
                                                        slider_min,
                                                        slider_max,
                                                        width,
                                                        &mut changed,
                                                    );
                                                });
                                            } else if let Some(rate) = precision {
                                                add_precision_slider_f32(
                                                    ui,
                                                    egui::Id::new(("precision", node.id, &p.key)),
                                                    &p.label,
                                                    f,
                                                    slider_min,
                                                    slider_max,
                                                    width,
                                                    rate,
                                                    &mut changed,
                                                );
                                            } else if soft_range.is_some() || narrow_slider {
                                                // A locked slider keeps its
                                                // thumb where it is and ignores
                                                // the pointer; the number field
                                                // above stays editable, so the
                                                // lock only stops a stray drag.
                                                let slider_locked =
                                                    intensity_locked || scale_slider_locked;
                                                ui.add_enabled_ui(!slider_locked, |ui| {
                                                    add_soft_slider_f32(
                                                        ui,
                                                        f,
                                                        slider_min,
                                                        slider_max,
                                                        width,
                                                        &mut changed,
                                                    );
                                                });
                                            } else {
                                                ui.add_enabled_ui(!scale_slider_locked, |ui| {
                                                    add_slider_f32(
                                                        ui,
                                                        f,
                                                        slider_min,
                                                        slider_max,
                                                        width,
                                                        &mut changed,
                                                    );
                                                });
                                            }
                                        }
                                        if intensity_row {
                                            let mut locked = intensity_locked;
                                            let response = if compact_lock {
                                                ui.add(egui::Checkbox::without_text(&mut locked))
                                            } else {
                                                ui.checkbox(
                                                    &mut locked,
                                                    RichText::new("Lock")
                                                        .size(theme::scaled(10.0))
                                                        .color(theme::TEXT_DIM),
                                                )
                                            }
                                            .on_hover_text(
                                                "Lock the Intensity slider so a drag cannot \
                                                 move it. The number field stays editable: \
                                                 type any value past the 1-5 travel.",
                                            );
                                            if response.changed() {
                                                intensity_lock = Some(locked);
                                            }
                                        }
                                    });
                                }
                                Value::Int(v) => {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        let drag_w = 72.0;
                                        let r = ui.add_sized(
                                            [drag_w, 18.0],
                                            egui::DragValue::new(v).speed(1.0),
                                        );
                                        if r.changed() {
                                            changed = true;
                                            if node.kind == NodeKind::Reformat
                                                && matches!(key.as_str(), "width" | "height")
                                            {
                                                reformat_size_edited = true;
                                            }
                                        }
                                        if numeric_range {
                                            let width = (ui.available_width() - 6.0).max(72.0);
                                            add_slider_i32(
                                                ui,
                                                v,
                                                min as i32,
                                                max as i32,
                                                width,
                                                &mut changed,
                                            );
                                        }
                                    });
                                }
                                Value::Bool(b) => {
                                    if ui.checkbox(b, "").changed() {
                                        changed = true;
                                    }
                                }
                                Value::Enum(e) => {
                                    let opts = p.options.clone();
                                    let text = opts
                                        .get(*e)
                                        .cloned()
                                        .unwrap_or_else(|| format!("{}", e));
                                    egui::ComboBox::from_id_salt(("enum", node.id, i))
                                        .width(150.0)
                                        .selected_text(text)
                                        .show_ui(ui, |ui| {
                                            for (oi, o) in opts.iter().enumerate() {
                                                if ui.selectable_label(*e == oi, o).clicked() {
                                                    *e = oi;
                                                    changed = true;
                                                    if node.kind == NodeKind::Reformat
                                                        && p.key == "preset"
                                                    {
                                                        reformat_preset = Some(oi);
                                                    }
                                                    if node.kind == NodeKind::Speck
                                                        && p.key == "screenType"
                                                    {
                                                        speck_screen = Some(oi);
                                                    }
                                                }
                                            }
                                        });
                                }
                                Value::Color(c) => {
                                    let grade_master = node.kind == NodeKind::Grade
                                        && grade_color_key(&p.key)
                                        && numeric_range;
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.horizontal(|ui| {
                                            crate::ui::color_picker::color_button(
                                                ui,
                                                grade_color_popup_id(node.id, &p.key),
                                                c,
                                                grade_master,
                                                if grade_master { min } else { 0.0 },
                                                if grade_master { max } else { 1.0 },
                                                if grade_master { step } else { 0.01 },
                                                &mut preferences.color_presets,
                                                &mut presets_dirty,
                                                &mut changed,
                                            );
                                            let readout = if grade_master {
                                                format!(
                                                    "{:.prec$} {:.prec$} {:.prec$}",
                                                    c[0], c[1], c[2], prec = DISPLAY_DECIMALS
                                                )
                                            } else {
                                                format!(
                                                    "{:.prec$} {:.prec$} {:.prec$} {:.prec$}",
                                                    c[0], c[1], c[2], c[3], prec = DISPLAY_DECIMALS
                                                )
                                            };
                                            ui.label(
                                                RichText::new(readout)
                                                    .size(theme::scaled(9.5))
                                                    .monospace()
                                                    .color(theme::TEXT_FAINT),
                                            );
                                            if viewer_pickable_color(node.kind, &p.key)
                                                && numeric_range
                                                && ui
                                                    .small_button("Pick")
                                                    .on_hover_text(
                                                        "Click a viewer pixel or drag a region to sample its average colour",
                                                    )
                                                    .clicked()
                                            {
                                                actions.push(Action::PickColor(
                                                    node.id,
                                                    p.key.clone(),
                                                ));
                                            }
                                        });
                                        if grade_master {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("All")
                                                        .size(theme::scaled(9.0))
                                                        .color(theme::TEXT_FAINT),
                                                );
                                                let slider_w =
                                                    (ui.available_width() - 10.0).max(64.0);
                                                let mut master = grade_master_value(c);
                                                let before = master;
                                                add_slider_f32(
                                                    ui,
                                                    &mut master,
                                                    min,
                                                    max,
                                                    slider_w,
                                                    &mut changed,
                                                );
                                                apply_grade_master_delta(
                                                    c, before, master, min, max,
                                                );
                                            });
                                        }
                                    });
                                }
                                Value::Vec2(v) => {
                                    let linked = vec2_link;
                                    let slider_id =
                                        egui::Id::new(("param-slider", node.id, p.key.clone()));
                                    ui.vertical(|ui| {
                                        edit_vec2_component(
                                            ui, slider_id, precision, v, 0, "x", min, max, step,
                                            numeric_range, linked, &mut changed,
                                        );
                                        edit_vec2_component(
                                            ui, slider_id, precision, v, 1, "y", min, max, step,
                                            numeric_range, linked, &mut changed,
                                        );
                                    });
                                }
                                Value::Points(points) => {
                                    let mut remove = None;
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            if ui
                                                .small_button(if animated { "Key Points" } else { "Animate Points" })
                                                .on_hover_text(
                                                    "Key the current spline and auto-key later point edits",
                                                )
                                                .clicked()
                                            {
                                                seed_points_key = true;
                                                *auto_key = true;
                                                changed = true;
                                            }
                                            if ui.small_button("+ point").clicked() {
                                                points.push(MaskPoint::new([0.5, 0.5], 0.0));
                                                changed = true;
                                            }
                                            if ui.small_button("Clear").clicked() {
                                                points.clear();
                                                changed = true;
                                            }
                                        });
                                        for (pi, point) in points.iter_mut().enumerate() {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!("{}", pi + 1))
                                                        .size(theme::scaled(9.0))
                                                        .color(theme::TEXT_FAINT),
                                                );
                                                if ui
                                                    .add_sized(
                                                        [72.0, 18.0],
                                                        egui::DragValue::new(&mut point.pos[0])
                                                            .speed(0.005)
                                                            .range(0.0..=1.0)
                                                            .min_decimals(DISPLAY_DECIMALS)
                                                            .max_decimals(DISPLAY_DECIMALS),
                                                    )
                                                    .changed()
                                                {
                                                    changed = true;
                                                }
                                                if ui
                                                    .add_sized(
                                                        [72.0, 18.0],
                                                        egui::DragValue::new(&mut point.pos[1])
                                                            .speed(0.005)
                                                            .range(0.0..=1.0)
                                                            .min_decimals(DISPLAY_DECIMALS)
                                                            .max_decimals(DISPLAY_DECIMALS),
                                                    )
                                                    .changed()
                                                {
                                                    changed = true;
                                                }
                                                add_slider_f32(
                                                    ui,
                                                    &mut point.falloff,
                                                    0.0,
                                                    0.5,
                                                    80.0,
                                                    &mut changed,
                                                );
                                                if ui.small_button("×").clicked() {
                                                    remove = Some(pi);
                                                }
                                            });
                                        }
                                    });
                                    if let Some(i) = remove {
                                        points.remove(i);
                                        changed = true;
                                    }
                                }
                                Value::Text(t) => {
                                    if node.kind == NodeKind::ChannelsManager
                                        && matches!(
                                            p.key.as_str(),
                                            "output_layer" | "channel_r" | "channel_g" | "channel_b" | "channel_a"
                                        )
                                    {
                                        // Natron-style selectors: A/B colour channels, constants
                                        // 0/1, and every EXR layer found on either input. Stored as
                                        // names so a changed file cannot silently remap channels.
                                        let mut options = if p.key == "output_layer" {
                                            let mut list = vec![
                                                crate::engine::channels_manager::COLOR_LAYER.to_string(),
                                            ];
                                            for layer in crate::engine::exr_io::layer_names(channels)
                                                .into_iter()
                                                .chain(crate::engine::exr_io::layer_names(b_channels))
                                            {
                                                if !list.contains(&layer) {
                                                    list.push(layer);
                                                }
                                            }
                                            list
                                        } else {
                                            crate::engine::channels_manager::channel_options(channels, b_channels)
                                        };
                                        if !options.iter().any(|o| o == t) {
                                            options.insert(0, t.clone());
                                        }
                                        egui::ComboBox::from_id_salt(("channels-manager-channel", node.id, i))
                                            .width(180.0)
                                            .selected_text(t.as_str())
                                            .show_ui(ui, |ui| {
                                                for option in &options {
                                                    if ui
                                                        .selectable_label(t == option, option)
                                                        .clicked()
                                                    {
                                                        *t = option.clone();
                                                        changed = true;
                                                        if p.key == "channel_r" && link_gba {
                                                            gba_update = Some(
                                                                crate::engine::channels_manager::gba_from_r(
                                                                    &options, t,
                                                                ),
                                                            );
                                                        }
                                                    }
                                                }
                                            });
                                    } else if uses_system_font_picker(node.kind, &p.key) {
                                        // All faces discovered on this machine, not the old
                                        // fixed eleven-item list. The selector stores a path,
                                        // so a saved project keeps the same face even if the
                                        // font order changes after an OS update.
                                        let current = t.clone();
                                        let scanning = !crate::engine::fonts::catalog_ready();
                                        ui.horizontal(|ui| {
                                            egui::ComboBox::from_id_salt(("font", node.id, i))
                                                .width(150.0)
                                                .selected_text(crate::engine::fonts::label_for(&current))
                                                .show_ui(ui, |ui| {
                                                    if scanning {
                                                        ui.add_enabled(
                                                            false,
                                                            egui::Label::new("Scanning installed fonts…"),
                                                        )
                                                        .on_hover_text(
                                                            "The bundled font is ready; system faces appear as they are indexed",
                                                        );
                                                        ui.ctx().request_repaint();
                                                    }
                                                    for entry in crate::engine::fonts::catalog().iter() {
                                                        if ui
                                                            .selectable_label(
                                                                entry.selector == current,
                                                                &entry.label,
                                                            )
                                                            .clicked()
                                                        {
                                                            *t = entry.selector.clone();
                                                            changed = true;
                                                        }
                                                    }
                                                });
                                            if ui
                                                .small_button("…")
                                                .on_hover_text("Load a font file that is not listed")
                                                .clicked()
                                            {
                                                if let Some(path) = rfd::FileDialog::new()
                                                    .add_filter("Fonts", &["ttf", "otf", "ttc", "otc"])
                                                    .pick_file()
                                                {
                                                    *t = crate::engine::fonts::selector_for_path(&path, 0);
                                                    changed = true;
                                                }
                                            }
                                        });
                                    } else if node.kind == NodeKind::ColorSpace
                                        && matches!(p.key.as_str(), "source_space" | "dest_space")
                                    {
                                        // Named spaces from the composition's OCIO
                                        // config. Stored as names, so a config that
                                        // gains or loses spaces cannot silently
                                        // reinterpret a saved conversion.
                                        let options = crate::engine::ocio::config_for(
                                            colour.config.as_deref(),
                                        )
                                        .map(|cfg| cfg.color_space_names())
                                        .unwrap_or_default();
                                        egui::ComboBox::from_id_salt(("color-space", node.id, i))
                                            .width(180.0)
                                            .selected_text(t.as_str())
                                            .show_ui(ui, |ui| {
                                                for option in &options {
                                                    if ui
                                                        .selectable_label(t == option, option)
                                                        .clicked()
                                                    {
                                                        *t = option.clone();
                                                        changed = true;
                                                    }
                                                }
                                            });
                                    } else if (node.kind == NodeKind::Text
                                        && p.key == "text")
                                        || (node.kind == NodeKind::Backdrop
                                            && p.key == "label")
                                    {
                                        let r = ui.add(
                                            egui::TextEdit::multiline(t)
                                                .desired_rows(4)
                                                .desired_width(finite_full_width(ui))
                                                .font(egui::TextStyle::Monospace)
                                                .hint_text("Type text · Enter for a new line"),
                                        );
                                        if r.changed() {
                                            changed = true;
                                        }
                                    } else {
                                    ui.horizontal(|ui| {
                                        let r = ui.add_sized(
                                            [160.0, 18.0],
                                            egui::TextEdit::singleline(t)
                                                .font(egui::TextStyle::Monospace),
                                        );
                                        if r.changed() {
                                            changed = true;
                                        }
                                        // The HDRI row gets a labelled button:
                                        // its file is rarely in the project
                                        // folder and a bare ellipsis reads as
                                        // "more options" rather than "browse".
                                        if is_path
                                            && ui
                                                .small_button(browse_button_label(
                                                    node.kind,
                                                    &p.key,
                                                ))
                                                .on_hover_text(if node.kind == NodeKind::Light3D
                                                    && p.key == "hdri_path"
                                                {
                                                    "Load an OpenEXR or Radiance HDR image"
                                                } else {
                                                    "Browse for a file"
                                                })
                                                .clicked()
                                        {
                                            let dialog = if node.kind == NodeKind::Custools
                                                && p.key == "custools_file"
                                            {
                                                rfd::FileDialog::new()
                                                    .add_filter("Noda custom tool", &["custools"])
                                                    .pick_file()
                                            } else if node.kind == NodeKind::FilmLook
                                                && p.key == "lut_file"
                                            {
                                                rfd::FileDialog::new()
                                                    .add_filter("Cube LUT", &["cube"])
                                                    .pick_file()
                                            } else if node.kind == NodeKind::Model3D
                                                && p.key == "model_path"
                                            {
                                                // One filter per family keeps
                                                // the dialog readable; the
                                                // combined entry is what most
                                                // people pick.
                                                rfd::FileDialog::new()
                                                    .add_filter(
                                                        "3D model",
                                                        crate::engine::scene::MODEL_EXTENSIONS,
                                                    )
                                                    .add_filter("glTF binary", &["glb"])
                                                    .add_filter("glTF", &["gltf"])
                                                    .add_filter("Wavefront OBJ", &["obj"])
                                                    .add_filter("FBX", &["fbx"])
                                                    .add_filter("Alembic", &["abc"])
                                                    .pick_file()
                                            } else if node.kind == NodeKind::DepthMap
                                                && p.key == "model"
                                            {
                                                rfd::FileDialog::new()
                                                    .add_filter("ONNX model", &["onnx"])
                                                    .pick_file()
                                            } else if node.kind == NodeKind::DepthMap
                                                && p.key == "runtime"
                                            {
                                                rfd::FileDialog::new()
                                                    .add_filter(
                                                        "ONNX Runtime",
                                                        &["dll", "so", "dylib"],
                                                    )
                                                    .pick_file()
                                            } else if node.kind == NodeKind::VdbIn
                                                && p.key == "path"
                                            {
                                                rfd::FileDialog::new()
                                                    .add_filter("OpenVDB", &["vdb"])
                                                    .add_filter("All files", &["*"])
                                                    .pick_file()
                                            } else if node.kind == NodeKind::Light3D
                                                && p.key == "hdri_path"
                                            {
                                                rfd::FileDialog::new()
                                                    .add_filter(
                                                        "HDRI (OpenEXR, Radiance)",
                                                        &["exr", "hdr", "pic"],
                                                    )
                                                    .add_filter("All files", &["*"])
                                                    .pick_file()
                                            } else if node.kind == NodeKind::Camera3D
                                                && p.key == "bg_path"
                                            {
                                                rfd::FileDialog::new()
                                                    .add_filter(
                                                        "Backdrop image",
                                                        &[
                                                            "exr", "png", "jpg", "jpeg", "tif", "tiff",
                                                            "dpx", "bmp", "tga", "hdr",
                                                        ],
                                                    )
                                                    .pick_file()
                                            } else if node.kind.is_output() {
                                                let ext = output_format.extension();
                                                rfd::FileDialog::new()
                                                    .add_filter(
                                                        output_format.label(),
                                                        &[ext],
                                                    )
                                                    .set_file_name(format!("out.{}", ext))
                                                    .save_file()
                                            } else {
                                                rfd::FileDialog::new()
                                                    .add_filter(
                                                        "Images & Video",
                                                        &[
                                                            "exr", "png", "jpg", "jpeg", "tif", "tiff", "dpx", "bmp", "tga", "hdr",
                                                            "mp4", "m4v", "mov", "avi", "mkv", "webm", "mxf", "mpg", "mpeg", "ts",
                                                        ],
                                                    )
                                                    .pick_file()
                                            };
                                            if let Some(path) = dialog {
                                                let vdb_sequence =
                                                    if node.kind == NodeKind::VdbIn
                                                        && p.key == "path"
                                                    {
                                                        crate::engine::sequence::Sequence::detect(&path)
                                                    } else {
                                                        None
                                                    };
                                                let text = path.to_string_lossy().to_string();
                                                *t = text.clone();
                                                changed = true;
                                                if node.kind == NodeKind::Custools {
                                                    custool_reload = Some(text.clone());
                                                }
                                                if node.kind == NodeKind::FileIn
                                                    && !crate::engine::video::is_video(&path)
                                                {
                                                    actions.push(Action::DetectSequence(node.id, text, false));
                                                }
                                                if node.kind == NodeKind::VdbIn && p.key == "path" {
                                                    if let Some(sequence) = vdb_sequence {
                                                        *t = sequence.pattern.clone();
                                                        vdb_sequence_to_apply = Some(sequence);
                                                    } else {
                                                        vdb_single_file = true;
                                                    }
                                                    vdb_fit_on_import = true;
                                                }
                                            }
                                        }
                        if node.kind == NodeKind::FileIn
                            && ui
                                .small_button("Seq")
                                .on_hover_text(
                                    "Re-scan the path in File for a numbered image series",
                                )
                                .clicked()
                        {
                            actions.push(Action::DetectSequence(node.id, t.clone(), true));
                        }
                        if node.kind == NodeKind::FileIn
                            && p.key == "path"
                            && ui
                                .small_button("Proxy")
                                .on_hover_text(
                                    "Build 1/2, 1/4 and 1/8 PNG proxies in the background. Interaction uses the selected Proxy Scale; exports still read the original file.",
                                )
                                .clicked()
                        {
                            actions.push(Action::BuildFileProxies(node.id));
                        }
                                        if node.kind == NodeKind::VdbIn
                                            && p.key == "path"
                                            && ui
                                                .small_button("Seq")
                                                .on_hover_text(
                                                    "Re-scan the path in File for a numbered VDB series",
                                                )
                                                .clicked()
                                        {
                                            if let Some(sequence) =
                                                crate::engine::sequence::Sequence::detect(Path::new(t.as_str()))
                                            {
                                                *t = sequence.pattern.clone();
                                                vdb_sequence_to_apply = Some(sequence);
                                                changed = true;
                                            }
                                        }
                                        if node.kind == NodeKind::FileIn
                                            && !channels.is_empty()
                                            && Path::new(t.as_str())
                                                .extension()
                                                .and_then(|ext| ext.to_str())
                                                .is_some_and(|ext| ext.eq_ignore_ascii_case("exr"))
                                            && ui
                                                .small_button("AOV")
                                                .on_hover_text(
                                                    "Create one Channels Manager per EXR AOV, then wrap File In, every pass and a 1920 px three-column Contact Sheet in a Backdrop",
                                                )
                                                .clicked()
                                        {
                                            actions.push(Action::CreateChannelManagers(node.id));
                                        }
                                        if is_exr_layer {
                                            let layers = crate::engine::exr_io::layer_names(channels);
                                            if !layers.is_empty() {
                                                let selected = if t.is_empty() {
                                                    "RGBA (input)"
                                                } else {
                                                    t.as_str()
                                                };
                                                egui::ComboBox::from_id_salt(("exr-layer", node.id))
                                                    .selected_text(selected)
                                                    .show_ui(ui, |ui| {
                                                        if ui
                                                            .selectable_label(t.is_empty(), "RGBA (input)")
                                                            .clicked()
                                                        {
                                                            t.clear();
                                                            changed = true;
                                                        }
                                                        for name in layers {
                                                            if ui
                                                                .selectable_label(t.as_str() == name.as_str(), &name)
                                                                .clicked()
                                                            {
                                                                *t = name;
                                                                changed = true;
                                                            }
                                                        }
                                                    });
                                            }
                                        }
                                    });
                                    }
                                }
                            }
                        });
                        attach_expression_menu(ui, node.id, p, &mut changed);
                        if seed_points_key {
                            let v = p.value_at(frame as f32);
                            let interp = p.key_interp_at(frame as f32);
                            p.set_key(frame as f32, v, interp);
                        }
                        let _ = auto_key_edit(p, frame, *auto_key, &value_before);
                        if let Some(value) =
                            uniform_scale_edit_value(&key, uniform_scale_on, &value_before, &p.value)
                        {
                            uniform_scale_value = Some(value);
                        }
                        if axis_link {
                            if let Some(delta) = axis_delta(&value_before, &p.value) {
                                if let Some(partner) = paired_axis_partner(&p.key) {
                                    linked_axis_delta = Some((partner, delta));
                                }
                            }
                        }
                        ui.end_row();
                        // The channel's image socket lives in the same drawer,
                        // right under the control it drives.
                        if node.kind == NodeKind::Material3D {
                            if let Some(slot) = material_socket_for_key(&key) {
                                material_socket_row(ui, node, slot, candidates, actions);
                            }
                        }
                    }
                });

            if let Some(index) = reformat_preset {
                if let Some((width, height)) = reformat_preset_dimensions(index) {
                    changed |= set_node_int_value(node, "width", width, frame, *auto_key);
                    changed |= set_node_int_value(node, "height", height, frame, *auto_key);
                }
            } else if reformat_size_edited {
                if let Some(p) = node.param_mut("preset") {
                    if p.value != Value::Enum(0) {
                        let before = p.value.clone();
                        p.value = Value::Enum(0);
                        let _ = auto_key_edit(p, frame, *auto_key, &before);
                        changed = true;
                    }
                }
            }

            if let Some(sequence) = vdb_sequence_to_apply {
                apply_vdb_sequence(node, &sequence);
                changed = true;
            } else if vdb_single_file {
                if let Some(param) = node.param_mut("sequence") {
                    param.value = Value::Bool(false);
                    changed = true;
                }
            }

            // A freshly imported VDB is fitted to the scene's reference Cube
            // (or the 2-unit default) unless the artist opted out. The fit runs
            // after the sequence controls are applied so the reference frame is
            // resolved with the final path pattern.
            if vdb_fit_on_import && node.b("vdb_auto_fit") && vdb_placement_editable(node) {
                if let Some((reference, grid)) = vdb_reference_grid(node, frame) {
                    let (target, label, from_cube) =
                        vdb_fit_target(vdb_fit_reference, node.f("vdb_fit_size"));
                    apply_vdb_placement(
                        node,
                        Some((&grid, reference)),
                        frame,
                        target,
                        &label,
                        from_cube,
                    );
                    changed = true;
                    let status_id = egui::Id::new(("vdb_reference_status", node.id));
                    ui.data_mut(|d| {
                        d.insert_temp(
                            status_id,
                            format!(
                                "Auto fit on import · timeline frame {reference} · {label}"
                            ),
                        )
                    });
                }
            }

            if let Some(message) = ofx_action_error {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("OpenFX action failed: {}", message))
                        .size(theme::scaled(9.0))
                        .color(theme::RED),
                );
            }

            if node.kind == NodeKind::VdbIn {
                // VDB presets, source-grid menus, placement actions and render
                // status are drawn by `ui::vdb::inspector` above the grid.
            }

            if let Some(path) = custool_reload {
                if let Ok(def) = crate::model::custools::CustoolDefinition::load(Path::new(&path)) {
                    crate::model::custools::apply_definition(node, &def, &path);
                }
            }

            if let Some(locked) = intensity_lock {
                // The lock is a plain flag, never a keyframed value, so it is
                // written without AutoKey.
                if set_node_bool(node, "intensity_lock", locked, frame, false) {
                    changed = true;
                }
            }
            if let Some(locked) = scale_lock {
                if set_node_bool(node, "lock_scale", locked, frame, false) {
                    changed = true;
                }
            }
            if let Some(unified) = uniform_scale_toggle {
                if set_node_bool(node, "uniform_scale", unified, frame, false) {
                    changed = true;
                }
                if unified {
                    let value = uniform_scale_anchor(node);
                    if set_uniform_scale(node, value, frame, *auto_key) {
                        changed = true;
                    }
                }
            } else if let Some(value) = uniform_scale_value {
                if set_uniform_scale(node, value, frame, *auto_key) {
                    changed = true;
                }
            }

            if let Some((partner, delta)) = linked_axis_delta {
                if let Some(p) = node.param_mut(&partner) {
                    if apply_linked_axis_delta(p, delta, frame, *auto_key) {
                        changed = true;
                    }
                }
            }

            if node.kind == NodeKind::GridWarp {
                let grid_id = egui::Id::new(("grid_warp_size", node.id));
                let cols = node.i("columns").clamp(2, 16) as usize;
                let rows = node.i("rows").clamp(2, 16) as usize;
                let old = node.points("points");
                // Only a point-count mismatch means Rows/Columns actually
                // changed. Trusting a stale UI hint caused loaded projects to
                // be resampled with the wrong source lattice.
                if old.len() != cols * rows {
                    let previous = ui.data(|d| d.get_temp::<[usize; 2]>(grid_id));
                    let from = previous
                        .filter(|[pc, pr]| pc * pr == old.len())
                        .or_else(|| {
                            crate::model::node::grid_dims_for_point_count(
                                old.len(),
                                previous.map(|p| p[0]).unwrap_or(cols),
                                previous.map(|p| p[1]).unwrap_or(rows),
                            )
                        })
                        .unwrap_or([cols, rows]);
                    let next = crate::model::node::resample_grid_points(
                        &old, from[0], from[1], cols, rows,
                    );
                    node.set_points("points", next);
                    changed = true;
                }
                ui.data_mut(|d| d.insert_temp(grid_id, [cols, rows]));
                ui.horizontal(|ui| {
                    if ui
                        .small_button("Reset Grid")
                        .on_hover_text("Restore a flat grid at the current resolution")
                        .clicked()
                    {
                        let before = node.param("points").map(|p| p.value.clone());
                        node.set_points(
                            "points",
                            crate::model::node::grid_warp_points(cols, rows),
                        );
                        if let (Some(before), Some(p)) =
                            (before, node.param_mut("points"))
                        {
                            if p.value != before {
                                changed = true;
                            }
                            changed |= auto_key_edit(p, frame, *auto_key, &before);
                        }
                    }
                });
            }

            if let Some(index) = speck_screen {
                changed |= apply_speck_screen_colour(node, index, frame, *auto_key);
            }

            if let Some([g, b, a]) = gba_update {
                for (key, value) in [("channel_g", g), ("channel_b", b), ("channel_a", a)] {
                    let before = node.param(key).map(|p| p.value.clone());
                    if let Some(param) = node.param_mut(key) {
                        if param.value.as_text() != value {
                            param.value = Value::Text(value);
                            changed = true;
                            if let Some(before) = before {
                                changed |= auto_key_edit(param, frame, *auto_key, &before);
                            }
                        }
                    }
                }
            }


            if node.kind.is_output() && output_format.needs_ffmpeg() {
                ui.add_space(3.0);
                ui.label(
                    RichText::new("requires FFmpeg")
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_FAINT),
                );
            }

            // ---- Expressions -----------------------------------------
            // Right-clicking a value cell is the primary entry point, but some
            // controls are custom inspectors (Roto, ColorLookup) or hidden in
            // the grid. This list makes every stored parameter reachable.
            theme::section_label(ui, "Expressions");
            let all_id = egui::Id::new(("show-all-expressions", node.id));
            let mut show_all = ui.data(|d| d.get_temp::<bool>(all_id).unwrap_or(false));
            let expressed = node
                .params
                .iter()
                .filter(|p| p.expression.as_deref().is_some_and(|e| !e.trim().is_empty()))
                .count();
            egui::CollapsingHeader::new(format!("Driven controls ({})", expressed))
                .default_open(expressed > 0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.toggle_value(&mut show_all, "Show all parameters").changed() {
                            ui.data_mut(|d| d.insert_temp(all_id, show_all));
                        }
                    });
                    egui::ScrollArea::vertical()
                        .max_height(170.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for i in 0..node.params.len() {
                                let p = &mut node.params[i];
                                let has_expression = p
                                    .expression
                                    .as_deref()
                                    .is_some_and(|e| !e.trim().is_empty());
                                if !show_all && !has_expression {
                                    continue;
                                }
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    // Hidden/custom controls have no grid row, so this
                                    // list is where they get their keyframe square.
                                    if node.kind.supports_animation_controls() {
                                        show_key_square(
                                            ui, node.id, p, frame, actions, &mut changed, true, false,
                                        );
                                    }
                                    ui.label(
                                        RichText::new(&p.key)
                                            .monospace()
                                            .size(theme::scaled(9.5))
                                            .color(if has_expression {
                                                EXPRESSION_COLOR
                                            } else {
                                                theme::TEXT_DIM
                                            }),
                                    );
                                    ui.label(
                                        RichText::new(expression_value_label(&p.value))
                                            .size(theme::scaled(9.0))
                                            .color(theme::TEXT_FAINT),
                                    );
                                    if ui.small_button("ƒ").clicked() {
                                        let text = p.expression.clone().unwrap_or_default();
                                        open_expression_editor(
                                            ui,
                                            node.id,
                                            &p.key,
                                            &text,
                                            p.expression_language,
                                        );
                                    }
                                    if has_expression && ui.small_button("×").clicked() {
                                        p.expression = None;
                                        p.expression_language = ExpressionLanguage::Native;
                                        changed = true;
                                    }
                                });
                            }
                        });
                    if expressed == 0 && !show_all {
                        ui.label(
                            RichText::new("No expressions yet.")
                                .size(theme::scaled(9.0))
                                .color(theme::TEXT_FAINT),
                        );
                    }
                });
            ui.add_space(3.0);

            // ---- Switch inputs ---------------------------------------
            if node.kind == NodeKind::Switch {
                theme::section_label(ui, "Switch");
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} inputs · 0-based", node.inputs.len()))
                            .size(theme::scaled(10.0))
                            .color(theme::TEXT_DIM),
                    );
                    if ui
                        .small_button("+ Input")
                        .on_hover_text("Add the next input slot")
                        .clicked()
                    {
                        actions.push(Action::SwitchInput(node.id, 1));
                    }
                    if ui
                        .small_button("− Input")
                        .on_hover_text("Remove the last input slot")
                        .clicked()
                        && node.inputs.len() > SWITCH_MIN_INPUTS
                    {
                        actions.push(Action::SwitchInput(node.id, -1));
                    }
                });
                ui.add_space(3.0);
            }

            // ---- 3D Scene objects ------------------------------------
            if node.kind == NodeKind::Scene3D {
                theme::section_label(ui, "3D Scene");
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} / {} objects",
                            node.inputs.len().saturating_sub(1),
                            SCENE_MAX_INPUTS - 1
                        ))
                        .size(theme::scaled(10.0))
                        .color(theme::TEXT_DIM),
                    );
                    if ui
                        .small_button("+ Object")
                        .on_hover_text("Add the next scene object socket")
                        .clicked()
                        && node.inputs.len() < SCENE_MAX_INPUTS
                    {
                        actions.push(Action::SceneInput(node.id, 1));
                    }
                    if ui
                        .small_button("− Object")
                        .on_hover_text("Remove the last scene object socket")
                        .clicked()
                        && node.inputs.len() > SCENE_MIN_INPUTS
                    {
                        actions.push(Action::SceneInput(node.id, -1));
                    }
                });
                ui.add_space(3.0);
            }

            // ---- MultiMerge foregrounds -------------------------------
            if node.kind == NodeKind::MultiMerge {
                let foregrounds = multimerge_foreground_count(node.inputs.len());
                theme::section_label(ui, "MultiMerge");
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{foregrounds} / {} foregrounds",
                            MULTIMERGE_MAX_FOREGROUNDS
                        ))
                        .size(theme::scaled(10.0))
                        .color(theme::TEXT_DIM),
                    );
                    if ui
                        .small_button("+ FG")
                        .on_hover_text("Add the next foreground and matte pair")
                        .clicked()
                        && foregrounds < MULTIMERGE_MAX_FOREGROUNDS
                    {
                        actions.push(Action::MultiMergeInput(node.id, 1));
                    }
                    if ui
                        .small_button("− FG")
                        .on_hover_text("Remove the last foreground and matte pair")
                        .clicked()
                        && foregrounds > MULTIMERGE_MIN_FOREGROUNDS
                    {
                        actions.push(Action::MultiMergeInput(node.id, -1));
                    }
                });
                ui.add_space(3.0);
            }

            // ---- OFX plugin --------------------------------------------
            if node.kind == NodeKind::Ofx {
                theme::section_label(ui, "OpenFX");
                let plugins = crate::ofx::plugin_list();
                let current_id = node.t("plugin");
                let current_label = plugins
                    .iter()
                    .find(|(id, _)| id == &current_id)
                    .map(|(_, label)| label.clone())
                    .filter(|label| !label.is_empty())
                    .unwrap_or_else(|| current_id.clone());
                egui::ComboBox::from_id_salt(("ofx-plugin", node.id))
                    .width(240.0)
                    .selected_text(current_label)
                    .show_ui(ui, |ui| {
                        for (id, label) in &plugins {
                            let caption = if label.is_empty() { id.clone() } else { label.clone() };
                            if ui.selectable_label(id == &current_id, caption).clicked() {
                                let before = node.param("plugin").map(|p| p.value.clone());
                                if let Some(p) = node.param_mut("plugin") {
                                    p.value = Value::Text(id.clone());
                                    if let Some(before) = &before {
                                        let _ = auto_key_edit(p, frame, *auto_key, before);
                                    }
                                }
                                let mut defaults = crate::ofx::default_params_for(id);
                                node.params.retain(|p| {
                                    p.key == "plugin"
                                        || !p.key.starts_with(crate::ofx::OFX_PARAM_PREFIX)
                                });
                                if !defaults.is_empty() {
                                    node.params.extend(defaults.drain(1..));
                                }
                                changed = true;
                            }
                        }
                    });
                if let Some(reason) = crate::ofx::unsupported_render_error(&current_id) {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Not supported in Noda: {}", reason))
                            .size(theme::scaled(9.0))
                            .color(theme::RED),
                    );
                    ui.label(
                        RichText::new(
                            "This node renders as a missing-image frame; Noda has no Vulkan/CUDA OFX host.",
                        )
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_DIM),
                    );
                }
                if let Some(Err(e)) = &ofx_descriptor {
                    ui.label(
                        RichText::new(format!("Plugin error: {}", e))
                            .size(theme::scaled(9.0))
                            .color(Color32::from_rgb(210, 110, 110)),
                    );
                }
                ui.add_space(3.0);
            }

            // ---- Film Look stock presets --------------------------------
            if node.kind == NodeKind::FilmLook {
                theme::section_label(ui, "Film Stock");
                ui.horizontal_wrapped(|ui| {
                    for (i, name) in [
                        "Clean",
                        "Warm",
                        "Cool",
                        "Noir",
                        "Bleach",
                    ]
                    .iter()
                    .enumerate()
                    {
                        if ui.small_button(*name).clicked() {
                            apply_filmlook_preset(node, i + 1);
                            changed = true;
                        }
                    }
                });
                ui.add_space(3.0);
            }

            // ---- Cryptomatte --------------------------------------------
            if node.kind == NodeKind::Cryptomatte {
                theme::section_label(ui, "Cryptomatte");
                let mut mode = node.e("view_mode");
                ui.horizontal(|ui| {
                    ui.label("View Mode");
                    egui::ComboBox::from_id_salt(("crypto-view", node.id))
                        .selected_text(if mode == 1 { "Matte" } else { "Combined" })
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(mode == 0, "Combined").clicked() {
                                mode = 0;
                            }
                            if ui.selectable_label(mode == 1, "Matte").clicked() {
                                mode = 1;
                            }
                        });
                    if ui
                        .small_button("Pick")
                        .on_hover_text("Click an object in the viewer to add it to the matte list · Esc cancels")
                        .clicked()
                    {
                        actions.push(Action::PickCrypto(node.id));
                    }
                });
                if let Some(param) = node.param_mut("view_mode") {
                    if param.value != Value::Enum(mode) {
                        param.value = Value::Enum(mode);
                        changed = true;
                    }
                }
                let current = node.t("set");
                let matches = |set: &&CryptomatteSet| {
                    !current.trim().is_empty()
                        && (set.name == current || set.key == current || set.label() == current)
                };
                let selected_label = crypto_sets
                    .iter()
                    .find(matches)
                    .map(|s| s.label())
                    .unwrap_or_else(|| {
                        if current.trim().is_empty() {
                            "Auto — first set".into()
                        } else {
                            current.clone()
                        }
                    });
                egui::ComboBox::from_id_salt(("crypto-set", node.id))
                    .width(220.0)
                    .selected_text(selected_label)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(current.trim().is_empty(), "Auto — first set")
                            .clicked()
                        {
                            changed |= set_node_text(node, "set", String::new(), frame, *auto_key);
                        }
                        for set in crypto_sets {
                            let label = set.label();
                            if ui
                                .selectable_label(matches(&set), label.clone())
                                .clicked()
                            {
                                changed |= set_node_text(node, "set", label, frame, *auto_key);
                            }
                        }
                    });
                if crypto_sets.is_empty() {
                    ui.label(
                        RichText::new("No Cryptomatte passes found.")
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_FAINT),
                    );
                } else {
                    let set = crypto_sets.iter().find(matches).unwrap_or(&crypto_sets[0]);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} · {} rank(s) · {} manifest name(s)",
                                set.name,
                                set.rank_count(),
                                set.manifest.len()
                            ))
                            .size(theme::scaled(9.0))
                            .color(theme::TEXT_FAINT),
                        );
                        if ui.small_button("All").on_hover_text("Select every manifest name").clicked()
                        {
                            let all = set
                                .manifest
                                .iter()
                                .map(|(name, _)| name.clone())
                                .collect::<Vec<_>>()
                                .join("; ");
                            changed |= set_node_text(node, "objects", all, frame, *auto_key);
                        }
                        if ui.small_button("Clear").clicked() {
                            changed |= set_node_text(node, "objects", String::new(), frame, *auto_key);
                        }
                    });
                    if set.manifest.is_empty() {
                    } else {
                        let mut objects = node.t("objects");
                        let tokens = selection_tokens(&objects);
                        egui::ScrollArea::vertical()
                            .max_height(92.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for (name, id) in &set.manifest {
                                    let active = tokens.iter().any(|t| {
                                        t == name || t.eq_ignore_ascii_case(&format!("0x{:08x}", id.to_bits()))
                                    });
                                    if ui
                                        .selectable_label(
                                            active,
                                            format!("{}   0x{:08x}", name, id.to_bits()),
                                        )
                                        .clicked()
                                    {
                                        objects = toggle_selection(&objects, name);
                                        changed = true;
                                    }
                                }
                            });
                        changed |= set_node_text(node, "objects", objects, frame, *auto_key);
                    }
                }
                ui.add_space(3.0);
            }

            // ---- camera solver -----------------------------------------
            if node.kind == NodeKind::CameraTracker3D {
                theme::section_label(ui, "Camera Solver");
                camera_tracker3d_controls(
                    ui,
                    node,
                    actions,
                    camera_solve_busy,
                    camera_solve_progress,
                    frame,
                    *auto_key,
                    &mut changed,
                    cam_tab,
                    track_progress,
                    tracking_id,
                );
            }

            // ---- tracker ------------------------------------------------
            if matches!(node.kind, NodeKind::Tracking2D | NodeKind::PlanarTracker) {
                let planar = node.kind == NodeKind::PlanarTracker;
                theme::section_label(ui, if planar { "Planar Tracker" } else { "Tracking 2D" });
                tracker_controls(
                    ui,
                    node,
                    actions,
                    &mut changed,
                    frame,
                    *auto_key,
                    planar,
                    tracking_id,
                );
                ui.add_space(3.0);
            }

            // ---- output frame rate -------------------------------------
            if node.kind.is_output() {
                theme::section_label(ui, "Output");
                let mut fps = node.f("fps");
                let fps_changed =
                    project_settings::fps_selector(ui, ("fileout-fps", node.id), &mut fps);
                if fps_changed {
                    let before = node.param("fps").map(|p| p.value.clone());
                    if let Some(p) = node.param_mut("fps") {
                        p.value = Value::Float(fps);
                        if let Some(before) = &before {
                            let _ = auto_key_edit(p, frame, *auto_key, before);
                        }
                    }
                    changed = true;
                }
            }

            // ---- Mask controls ----------------------------------------
            if node.kind.mask_slot() != usize::MAX {
                theme::section_label(ui, "Mask");
                let options = node
                    .param("mask_channel")
                    .map(|p| p.options.clone())
                    .unwrap_or_else(|| {
                        crate::engine::MASK_CHANNEL_OPTIONS
                            .iter()
                            .map(|s| s.to_string())
                            .collect()
                    });
                let combine_options = node
                    .param("mask_combine")
                    .map(|p| p.options.clone())
                    .unwrap_or_else(|| {
                        crate::engine::MASK_COMBINE_OPTIONS
                            .iter()
                            .map(|s| s.to_string())
                            .collect()
                    });
                let mut channel = node.e("mask_channel");
                let mut combine = node.e("mask_combine");
                let mut invert = node.b("mask_invert");
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Channel")
                            .size(theme::scaled(theme::PARAM_LABEL))
                            .color(theme::TEXT_DIM),
                    );
                    let selected = options
                        .get(channel)
                        .cloned()
                        .unwrap_or_else(|| channel.to_string());
                    egui::ComboBox::from_id_salt(("mask-channel", node.id))
                        .width(120.0)
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for (i, option) in options.iter().enumerate() {
                                if ui.selectable_label(channel == i, option).clicked() {
                                    channel = i;
                                    changed = true;
                                }
                            }
                        });
                    if ui.checkbox(&mut invert, "Invert").changed() {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Combine")
                            .size(theme::scaled(theme::PARAM_LABEL))
                            .color(theme::TEXT_DIM),
                    );
                    let selected = combine_options
                        .get(combine)
                        .cloned()
                        .unwrap_or_else(|| combine.to_string());
                    egui::ComboBox::from_id_salt(("mask-combine", node.id))
                        .width(120.0)
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for (i, option) in combine_options.iter().enumerate() {
                                if ui.selectable_label(combine == i, option).clicked() {
                                    combine = i;
                                    changed = true;
                                }
                            }
                        });
                });
                for (key, next) in [
                    ("mask_channel", Value::Enum(channel)),
                    ("mask_combine", Value::Enum(combine)),
                    ("mask_invert", Value::Bool(invert)),
                ] {
                    let before = node.param(key).map(|p| p.value.clone());
                    if let Some(p) = node.param_mut(key) {
                        if p.value != next {
                            p.value = next;
                            changed = true;
                            if let Some(before) = &before {
                                changed |= auto_key_edit(p, frame, *auto_key, before);
                            }
                        }
                    }
                }
                ui.add_space(3.0);
            }

            // ---- inputs ------------------------------------------------
            // A 3D Material draws its sockets inside the drawer of the channel
            // each one drives, so the flat list would only duplicate them.
            let flat_inputs = if node.kind == NodeKind::Material3D {
                0
            } else {
                node.inputs.len()
            };
            if flat_inputs > 0 {
                theme::section_label(ui, "Inputs");
                let labels = node.input_labels();
                egui::Grid::new(("inputs", node.id))
                    .num_columns(2)
                    .spacing([6.0, 3.0])
                    .show(ui, |ui| {
                        for i in 0..flat_inputs {
                            let label = labels.get(i).map(String::as_str).unwrap_or("Input");
                            ui.label(
                                RichText::new(label)
                                    .size(theme::scaled(theme::PARAM_LABEL))
                                    .color(theme::TEXT_DIM),
                            );
                            input_socket_cell(ui, node.id, i, node.inputs[i], candidates, actions);
                            ui.end_row();
                        }
                    });
            }

            // ---- Strength ----------------------------------------------
            // Strength is universal but conceptually separate from the
            // operator's own controls, so it gets its own section at the very
            // bottom instead of sharing the Controls grid.
            if node.param("strength").is_some() {
                theme::section_label(ui, "Strength");
                let supports_keys = node.kind.supports_animation_controls();
                if let Some(p) = node.param_mut("strength") {
                    let default = defaults.iter().find(|d| d.key == "strength");
                    show_strength_row(
                        ui,
                        node_id,
                        p,
                        default,
                        actions,
                        frame,
                        auto_key,
                        supports_keys,
                        &mut changed,
                    );
                }
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "id {}   pos {:.0},{:.0}",
                        node.id, node.pos[0], node.pos[1]
                    ))
                    .size(theme::scaled(9.0))
                    .color(Color32::from_rgb(96, 96, 96)),
                );
            });
            ui.add_space(4.0);
            let _ = Vec2::ZERO;
        });

    if presets_dirty {
        // The palette is shared by every swatch and survives a restart, like
        // node presets. Save once per edit batch instead of on every click.
        let _ = preferences.save();
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Interp;

    #[test]
    fn inspector_rename_commits_on_enter_or_focus_loss_only() {
        assert_eq!(
            param_rename_commit("New Name", "Old Name", true, false, false),
            Some("New Name".to_string())
        );
        assert_eq!(
            param_rename_commit(" New Name ", "Old Name", false, true, false),
            Some("New Name".to_string())
        );
        assert_eq!(
            param_rename_commit("New Name", "Old Name", false, false, false),
            None
        );
        assert_eq!(
            param_rename_commit("New Name", "Old Name", true, false, true),
            None
        );
        assert_eq!(
            param_rename_commit("Old Name", "Old Name", true, false, false),
            None
        );
    }

    #[test]
    fn file_out_render_buttons_target_the_inspected_node() {
        let output = Node::new(42, NodeKind::FileOut, "FileOut1".into(), [0.0, 0.0]);
        let render = file_out_render_action(&output, false).unwrap();
        assert!(matches!(render, Action::RenderNode(42)));

        let range = file_out_render_action(&output, true).unwrap();
        match range {
            Action::RenderRange(Some(42)) => {}
            other => panic!("Range must carry the inspected FileOut, got {other:?}"),
        }

        let grade = Node::new(7, NodeKind::Grade, "Grade1".into(), [0.0, 0.0]);
        assert!(file_out_render_action(&grade, false).is_none());
        assert!(file_out_render_action(&grade, true).is_none());
    }

    #[test]
    fn light_exposes_shadow_controls_in_an_open_drawer() {
        let params = NodeKind::Light3D.default_params();
        let cast = params.iter().find(|p| p.key == "cast_shadow").unwrap();
        let self_shadow = params.iter().find(|p| p.key == "self_shadow").unwrap();
        assert_eq!(cast.group, "Shadow");
        assert_eq!(self_shadow.group, "Shadow");
        assert_eq!(cast.value, crate::model::Value::Bool(false));
        assert_eq!(self_shadow.value, crate::model::Value::Bool(true));
        assert!(drawer_default_open("Shadow"), "shadows must be discoverable");
    }

    #[test]
    fn multimerge_hides_knobs_for_foreground_slots_that_do_not_exist() {
        let node = Node::new(1, NodeKind::MultiMerge, "MultiMerge1".into(), [0.0, 0.0]);
        assert!(!multimerge_param_hidden(&node, "fg0_blend"));
        assert!(!multimerge_param_hidden(&node, "fg0_mask_channel"));
        assert!(multimerge_param_hidden(&node, "fg1_blend"));
        assert!(multimerge_param_hidden(&node, "fg1_opacity"));
        assert!(multimerge_param_hidden(&node, "fg1_mask_invert"));

        let mut grown = node.clone();
        assert!(grown.set_multimerge_inputs(2));
        assert!(!multimerge_param_hidden(&grown, "fg1_blend"));
        assert!(!multimerge_param_hidden(&grown, "fg1_mask_channel"));
        assert!(multimerge_param_hidden(&grown, "fg2_opacity"));
        assert!(multimerge_param_hidden(&grown, "fg2_mask_invert"));
    }

    #[test]
    fn hdri_path_gets_a_labelled_browse_button() {
        assert!(param_is_path(NodeKind::Light3D, "hdri_path"));
        assert!(!param_is_path(NodeKind::Light3D, "hdri_rotation"));
        assert_eq!(browse_button_label(NodeKind::Light3D, "hdri_path"), "Load");
        assert_eq!(browse_button_label(NodeKind::Light3D, "hdri_samples"), "…");
        assert_eq!(browse_button_label(NodeKind::VdbIn, "path"), "…");
    }

    #[test]
    fn contrast_lum_slider_is_narrow_but_manual_range_is_not() {
        let param = NodeKind::ContrastLum
            .default_params()
            .into_iter()
            .find(|p| p.key == "contrast")
            .unwrap();
        assert_eq!((param.min, param.max), (0.0, 4.0));
        assert_eq!(
            param_slider_range(NodeKind::ContrastLum, "contrast", param.min, param.max),
            (0.75, 1.25)
        );
        assert_eq!(
            param_slider_range(NodeKind::ContrastRGB, "contrast", param.min, param.max),
            (0.0, 4.0)
        );
    }

    #[test]
    fn corner_pin_sliders_use_a_fine_units_per_pixel_rate() {
        for key in ["tl", "tr", "br", "bl"] {
            assert_eq!(
                precision_rate(NodeKind::CornerPin, key),
                Some(PrecisionRate {
                    normal: 0.002,
                    fine: 0.0002,
                }),
                "{key} should be nudged, not scrubbed"
            );
        }
        assert_eq!(precision_rate(NodeKind::CornerPin, "mix"), None);
    }

    #[test]
    fn reformat_numeric_fields_have_no_sliders() {
        for key in ["width", "height"] {
            assert!(
                !param_has_slider(NodeKind::Reformat, key, true),
                "{key} should be typed or driven by a preset"
            );
        }
        assert!(param_has_slider(NodeKind::Crop, "left", true));
    }

    #[test]
    fn switch_index_has_no_slider() {
        assert!(!param_has_slider(NodeKind::Switch, "which", true));
        assert!(param_has_slider(NodeKind::Crop, "left", true));
    }

    #[test]
    fn text3d_uses_the_installed_font_picker() {
        assert!(uses_system_font_picker(NodeKind::Text, "font"));
        assert!(uses_system_font_picker(NodeKind::Text3D, "font"));
        assert!(!uses_system_font_picker(NodeKind::Text3D, "body"));
        assert!(!uses_system_font_picker(NodeKind::Card3D, "font"));
    }

    #[test]
    fn light_intensity_slider_travels_1_to_5_but_the_field_accepts_more() {
        let params = NodeKind::Light3D.default_params();
        let intensity = params.iter().find(|p| p.key == "intensity").unwrap();
        // The authored range is what the numeric box enforces: a sun or a
        // bounce can be typed at 100 and stays there.
        assert_eq!((intensity.min, intensity.max), (0.0, 100.0));
        assert_eq!(
            param_slider_range(NodeKind::Light3D, "intensity", intensity.min, intensity.max),
            (1.0, 5.0)
        );
        // Narrowing is what routes the row through the clamped-copy slider, so
        // a typed value is never overwritten by a repaint.
        let (lo, hi) = param_slider_range(
            NodeKind::Light3D,
            "intensity",
            intensity.min,
            intensity.max,
        );
        assert!(lo > intensity.min || hi < intensity.max);
        // Other lights' sliders keep their full authored travel.
        assert_eq!(
            param_slider_range(NodeKind::Light3D, "range", 0.001, 100000.0),
            (0.001, 100000.0)
        );
    }

    #[test]
    fn light_intensity_lock_defaults_to_unlocked_and_serialises() {
        let params = NodeKind::Light3D.default_params();
        let lock = params.iter().find(|p| p.key == "intensity_lock").unwrap();
        assert_eq!(lock.value, Value::Bool(false));
        assert_eq!(lock.label, "Lock Intensity");
        assert_eq!(lock.group, "Light");
        // The flag must not be a keyframe target: it is a UI guard.
        assert!(!lock.is_animated());
    }

    #[test]
    fn inspector_header_wraps_only_when_the_panel_is_narrow() {
        assert!(param_header_should_wrap(540.0));
        assert!(param_header_should_wrap(PARAM_HEADER_WRAP_WIDTH - 1.0));
        assert!(!param_header_should_wrap(PARAM_HEADER_WRAP_WIDTH));
        assert!(!param_header_should_wrap(900.0));
    }

    #[test]
    fn camera_tracker_text_stays_in_the_readable_band() {
        // 9 pt was unreadable, 18 pt then overflowed the panel, so the size
        // settled at 13 pt. Guard both ends: a regression to either extreme
        // has already been reported once and should fail here first.
        assert!(
            (12.0..=15.0).contains(&CAM_TRACKER_TEXT),
            "camera tracker body text left the readable band: {CAM_TRACKER_TEXT}"
        );
        assert_eq!(
            CAM_TRACKER_HEADING,
            CAM_TRACKER_TEXT + 1.0,
            "headings must stay one point above body text"
        );
        // Explanatory paragraphs are meant to read larger than the app's
        // default Body style, otherwise they stop standing apart from the
        // control labels they describe.
        assert!(CAM_TRACKER_TEXT > 11.5);
    }

    fn count_meshes(shape: &egui::Shape, total: &mut usize) {
        match shape {
            egui::Shape::Mesh(_) => *total += 1,
            egui::Shape::Vec(v) => v.iter().for_each(|s| count_meshes(s, total)),
            _ => {}
        }
    }

    fn inspector_meshes(kind: NodeKind) -> usize {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let mut node = Node::new(1, kind, "Probe1".into(), [0.0, 0.0]);
        let mut actions = Vec::new();
        let mut auto_key = false;
        let mut total = 0;
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(360.0, 900.0),
                )),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        &mut node,
                        &Format::default(),
                        &[],
                        false,
                        None,
                        &mut actions,
                        &[],
                        &[],
                        &[],
                        1,
                        &mut auto_key,
                        &HashMap::new(),
                        false,
                        None,
                        None,
                        None,
                        &crate::engine::ocio::ColourSettings::default(),
                        None,
                        None,
                        &mut Preferences::default(),
                    );
                });
            });
            total = 0;
            for clipped in &output.shapes {
                count_meshes(&clipped.shape, &mut total);
            }
        }
        total
    }

    #[test]
    fn adjust_hsv_draws_the_hue_strip_above_its_slider() {
        // The strip is a gradient mesh, the only one this inspector draws.
        assert_eq!(
            inspector_meshes(NodeKind::AdjustHSV),
            1,
            "the hue strip is missing from the Adjust HSV inspector"
        );
        assert_eq!(
            inspector_meshes(NodeKind::Grade),
            0,
            "the hue strip leaked onto another node"
        );
    }

    #[test]
    fn adjust_hsv_value_gets_a_slider_without_a_bounded_range() {
        let val = NodeKind::AdjustHSV
            .default_params()
            .into_iter()
            .find(|p| p.key == "val")
            .unwrap();
        // Unbounded on purpose: the value channel is a multiplier and HDR
        // values above 1 must survive.
        assert!(!val.has_bounded_range());
        assert!(param_has_slider(NodeKind::AdjustHSV, "val", false));
        assert_eq!(soft_slider_range(NodeKind::AdjustHSV, "val"), Some((-1.0, 2.0)));
        // A bounded parameter keeps its own travel and needs no window.
        assert!(param_has_slider(NodeKind::Grade, "gain", true));
        assert_eq!(soft_slider_range(NodeKind::Grade, "gain"), None);
        assert!(!param_has_slider(NodeKind::Grade, "gain", false));
    }

    #[test]
    fn key_arrows_visit_strict_neighbours() {
        let mut p = Param::float("x", "X", 0.0, 0.0, 10.0);
        p.set_key(10.0, Value::Float(1.0), Interp::Linear);
        p.set_key(20.0, Value::Float(5.0), Interp::Linear);
        p.set_key(30.0, Value::Float(9.0), Interp::Linear);

        assert_eq!(key_frames_around(&p, 5), (None, Some(10)));
        assert_eq!(key_frames_around(&p, 10), (None, Some(20)));
        assert_eq!(key_frames_around(&p, 15), (Some(10), Some(20)));
        assert_eq!(key_frames_around(&p, 30), (Some(20), None));
    }

    #[test]
    fn parameter_name_reset_restores_default_and_clears_overrides() {
        let mut node = Node::new(1, NodeKind::Blur, "Blur1".into(), [0.0, 0.0]);
        let defaults = node.kind.default_params();
        let default = defaults
            .iter()
            .find(|p| p.key == "radius")
            .unwrap()
            .clone();

        let p = node.param_mut("radius").unwrap();
        p.value = Value::Float(42.0);
        p.set_key(10.0, Value::Float(99.0), Interp::Linear);
        p.expression = Some("time".into());

        assert!(reset_param(p, Some(&default)));

        let p = node.param("radius").unwrap();
        assert_eq!(p.value, default.value);
        assert!(p.keys.is_empty());
        assert_eq!(p.expression, None);
        assert_eq!(p.expression_language, default.expression_language);
    }

    #[test]
    fn reset_all_restores_every_default_and_keeps_dynamic_controls() {
        let mut node = Node::new(1, NodeKind::Camera3D, "Cam1".into(), [0.0, 0.0]);
        node.param_mut("translate_x").unwrap().value = Value::Float(321.0);
        node.param_mut("translate_x")
            .unwrap()
            .set_key(10.0, Value::Float(999.0), Interp::Linear);
        node.param_mut("focal").unwrap().expression = Some("time".into());
        node.params.push(Param::float("dynamic", "Dynamic", 7.0, 0.0, 10.0));

        assert!(reset_all_params(&mut node));

        let defaults = NodeKind::Camera3D.default_params();
        assert_eq!(node.param("translate_x").unwrap().value, defaults.iter().find(|p| p.key == "translate_x").unwrap().value);
        assert!(node.param("translate_x").unwrap().keys.is_empty());
        assert_eq!(node.param("focal").unwrap().expression, None);
        // Dynamically added sockets/controls have no static default to lose.
        assert_eq!(node.param("dynamic").unwrap().value.as_f32(), 7.0);
        // A second reset has nothing to do.
        assert!(!reset_all_params(&mut node));
    }

    #[test]
    fn precision_rates_are_slow_for_3d_transforms_only() {
        let translate = precision_rate(NodeKind::Camera3D, "translate_x").unwrap();
        assert!((translate.normal - 0.25).abs() < 1e-6);
        assert!(translate.fine < translate.normal);
        let scale = precision_rate(NodeKind::Projector3D, "scale").unwrap();
        assert!(scale.normal < 0.01);
        let model = precision_rate(NodeKind::Model3D, "scale_x").unwrap();
        assert!((model.normal - 0.001).abs() < 1e-6);
        assert!(model.fine < model.normal);
        for key in ["width", "height", "scale_z"] {
            let card = precision_rate(NodeKind::Card3D, key).unwrap();
            assert_eq!(card.normal, model.normal, "Card3D {key} slider is too fast");
            assert_eq!(card.fine, model.fine);
        }
        let transform = precision_rate(NodeKind::Transform3D, "scale_x").unwrap();
        assert!((transform.normal - 0.004).abs() < 1e-6);
        assert!(precision_rate(NodeKind::Blur, "radius").is_none());
        assert!(precision_rate(NodeKind::Camera3D, "enabled").is_none());
    }

    #[test]
    fn reset_without_a_default_leaves_the_parameter_alone() {
        let mut p = Param::float("x", "X", 7.0, 0.0, 10.0);
        assert!(!reset_param(&mut p, None));
        assert_eq!(p.value.as_f32(), 7.0);
    }

    #[test]
    fn reset_flash_blends_to_orange() {
        assert_eq!(blend_color(theme::TEXT_DIM, RESET_ORANGE, 0.0), theme::TEXT_DIM);
        assert_eq!(blend_color(theme::TEXT_DIM, RESET_ORANGE, 1.0), RESET_ORANGE);
    }

    #[test]
    fn slider_ignores_a_release_frame_update_after_the_pointer_is_up() {
        assert!(stale_slider_edit_state(false, true));
        assert!(!stale_slider_edit_state(true, true));
        assert!(!stale_slider_edit_state(false, false));
    }

    #[test]
    fn linked_vec2_components_move_by_the_same_delta() {
        let mut value = [0.2_f32, 0.4_f32];
        value[0] = 0.35;
        propagate_vec2_link(&mut value, 0, 0.2);
        assert!((value[0] - 0.35).abs() < 1e-6);
        assert!((value[1] - 0.55).abs() < 1e-6);

        value[1] = 1.0;
        propagate_vec2_link(&mut value, 1, 0.55);
        assert!((value[0] - 0.8).abs() < 1e-6);
        assert!((value[1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn linked_axis_delta_moves_and_keys_the_partner() {
        let mut p = Param::float("y", "Y", 2.0, -10.0, 10.0);
        assert!(apply_linked_axis_delta(&mut p, AxisDelta::Float(1.5), 4, true));
        assert_eq!(p.value.as_f32(), 3.5);
        assert_eq!(p.key_at(4.0).unwrap().value.as_f32(), 3.5);

        let mut p = Param::float("y", "Y", 9.5, -10.0, 10.0);
        assert!(apply_linked_axis_delta(&mut p, AxisDelta::Float(1.5), 4, true));
        assert_eq!(p.value.as_f32(), 10.0);

        let mut p = Param::float("y", "Y", 10.0, -10.0, 10.0);
        assert!(!apply_linked_axis_delta(&mut p, AxisDelta::Float(1.5), 4, true));
    }

    #[test]
    fn model3d_uniform_scale_writes_all_three_axes() {
        let mut node = Node::new(1, NodeKind::Model3D, "Model".into(), [0.0, 0.0]);
        assert!(set_uniform_scale(&mut node, 2.5, 4, false));
        assert_eq!(node.f("scale_x"), 2.5);
        assert_eq!(node.f("scale_y"), 2.5);
        assert_eq!(node.f("scale_z"), 2.5);
        assert!(!set_uniform_scale(&mut node, 2.5, 4, false));
    }

    #[test]
    fn card3d_uniform_scale_writes_width_height_and_depth() {
        let mut node = Node::new(1, NodeKind::Card3D, "Card".into(), [0.0, 0.0]);
        assert!(node.param("uniform_scale").is_some());
        assert!(node.param("scale_z").is_some());
        assert!(set_uniform_scale(&mut node, 3.0, 4, false));
        assert_eq!(node.f("width"), 3.0);
        assert_eq!(node.f("height"), 3.0);
        assert_eq!(node.f("scale_z"), 3.0);
        assert!(!set_uniform_scale(&mut node, 3.0, 4, false));
        assert_eq!(uniform_scale_anchor(&node), 3.0);
    }

    #[test]
    fn uniform_scale_only_captures_the_row_that_changed() {
        let before = Value::Float(1.0);
        let edited = Value::Float(2.5);

        assert_eq!(
            uniform_scale_edit_value("scale_x", true, &before, &edited),
            Some(2.5)
        );
        assert_eq!(
            uniform_scale_edit_value("width", true, &before, &edited),
            Some(2.5)
        );
        assert_eq!(
            uniform_scale_edit_value("scale_z", true, &before, &edited),
            Some(2.5)
        );
        // An unedited axis must never win over the row the artist moved.
        assert_eq!(
            uniform_scale_edit_value("scale_z", true, &before, &before),
            None
        );
        assert_eq!(
            uniform_scale_edit_value("scale_x", false, &before, &edited),
            None
        );
        assert_eq!(
            uniform_scale_edit_value("opacity", true, &before, &edited),
            None
        );
    }

    #[test]
    fn linked_integer_axis_delta_moves_and_keys_the_partner() {
        let before = Value::Int(1);
        let after = Value::Int(4);
        assert_eq!(axis_delta(&before, &after), Some(AxisDelta::Int(3)));

        let mut p = Param::int("size_y", "Size Y", 1, 0, 100);
        assert!(apply_linked_axis_delta(&mut p, AxisDelta::Int(3), 6, true));
        assert_eq!(p.value, Value::Int(4));
        assert_eq!(p.key_at(6.0).unwrap().value, Value::Int(4));

        let mut p = Param::int("size_y", "Size Y", 99, 0, 100);
        assert!(apply_linked_axis_delta(&mut p, AxisDelta::Int(3), 6, true));
        assert_eq!(p.value, Value::Int(100));
    }

    #[test]
    fn link_xy_state_is_node_specific_and_shows_only_for_axis_controls() {
        let ctx = egui::Context::default();
        assert!(!xy_linked(&ctx, 1, LINK_XY_SCOPE));
        set_xy_linked(&ctx, 1, LINK_XY_SCOPE, true);
        assert!(xy_linked(&ctx, 1, LINK_XY_SCOPE));
        assert!(!xy_linked(&ctx, 2, LINK_XY_SCOPE));

        let transform = Node::new(1, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);
        assert_eq!(paired_axis_scope(&transform, "x").as_deref(), Some("xy"));
        assert_eq!(paired_axis_partner("scale_x").as_deref(), Some("scale_y"));
        assert!(has_linkable_xy_controls(&transform));

        let erode = Node::new(2, NodeKind::Erode, "Erode1".into(), [0.0, 0.0]);
        assert_eq!(paired_axis_scope(&erode, "size_x").as_deref(), Some("size"));
        assert_eq!(paired_axis_scope(&erode, "size_y").as_deref(), Some("size"));
        assert_eq!(paired_axis_partner("size_x").as_deref(), Some("size_y"));
        assert!(has_linkable_xy_controls(&erode));

        let noise = Node::new(3, NodeKind::Noise, "Noise1".into(), [0.0, 0.0]);
        assert_eq!(paired_axis_scope(&noise, "scale"), None);
        assert!(!has_linkable_xy_controls(&noise));
    }

    #[test]
    fn transform_links_translate_and_scale_separately() {
        let transform = Node::new(1, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);

        // Translate (x/y), Scale (scale_x/scale_y) and Pivot (centre_x/centre_y)
        // each own a toggle; Rotate is a single control.
        assert_eq!(
            linkable_drawer_groups(&transform),
            vec![
                "Translate".to_string(),
                "Scale".to_string(),
                "Pivot".to_string()
            ]
        );
        assert!(group_has_linkable_xy(&transform, "Translate"));
        assert!(group_has_linkable_xy(&transform, "Scale"));
        assert!(!group_has_linkable_xy(&transform, "Rotate"));
        assert!(!group_has_linkable_xy(&transform, "Options"));

        // The two drawers keep independent link state on the same node.
        let ctx = egui::Context::default();
        let translate = drawer_link_scope("Translate");
        let scale = drawer_link_scope("Scale");
        assert!(!xy_linked(&ctx, 1, &translate));
        assert!(!xy_linked(&ctx, 1, &scale));
        set_xy_linked(&ctx, 1, &translate, true);
        assert!(xy_linked(&ctx, 1, &translate));
        assert!(!xy_linked(&ctx, 1, &scale), "Scale must stay unlinked");

        // Corner Pin has no groups, so it keeps the node-wide fallback toggle.
        let corners = Node::new(4, NodeKind::CornerPin, "CornerPin1".into(), [0.0, 0.0]);
        assert!(linkable_drawer_groups(&corners).is_empty());
        assert!(has_linkable_xy_controls(&corners));

        // File In and Viewer keep the flat grid and offer no toggle at all.
        let file_in = Node::new(5, NodeKind::FileIn, "FileIn1".into(), [0.0, 0.0]);
        assert!(linkable_drawer_groups(&file_in).is_empty());
    }

    #[test]
    fn auto_key_starts_a_new_animation_when_enabled() {
        let mut p = Param::float("x", "X", 0.0, 0.0, 1.0);
        let before = p.value.clone();
        p.value = Value::Float(0.25);

        assert!(auto_key_edit(&mut p, 7, true, &before));

        assert!(p.is_animated());
        assert_eq!(p.key_at(7.0).unwrap().value.as_f32(), 0.25);
    }

    #[test]
    fn keyed_parameters_keep_auto_keying_without_the_switch() {
        let mut p = Param::float("x", "X", 0.0, 0.0, 1.0);
        p.set_key(1.0, Value::Float(0.0), Default::default());
        let before = p.value_at(9.0);
        p.value = Value::Float(0.75);

        assert!(auto_key_edit(&mut p, 9, false, &before));

        assert_eq!(p.key_at(9.0).unwrap().value.as_f32(), 0.75);
    }

    #[test]
    fn unkeyed_edits_stay_static_without_auto_key() {
        let mut p = Param::float("x", "X", 0.0, 0.0, 1.0);
        let before = p.value.clone();
        p.value = Value::Float(0.5);

        assert!(!auto_key_edit(&mut p, 12, false, &before));

        assert!(!p.is_animated());
        assert_eq!(p.value.as_f32(), 0.5);
    }

    #[test]
    fn text_node_inspector_can_be_drawn() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let mut node = Node::new(1, NodeKind::Text, "Text1".into(), [0.0, 0.0]);
        let mut actions = Vec::new();
        let mut auto_key = false;

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show(
                    ui,
                    &mut node,
                    &Format::default(),
                    &[],
                    false,
                    None,
                    &mut actions,
                    &[],
                    &[],
                    &[],
                    1,
                    &mut auto_key,
                    &HashMap::new(),
                    false,
                    None,
                    None,
                    None,
                    &crate::engine::ocio::ColourSettings::default(),
                    None,
                    None,
                    &mut Preferences::default(),
                );
            });
        });
    }

    #[test]
    fn light_inspector_draws_with_and_without_the_intensity_lock() {
        // The lock is drawn inside the Intensity row rather than as a row of
        // its own, so this also proves the inline toggle keeps the row layout
        // valid and never writes to the value it is guarding.
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let mut node = Node::new(1, NodeKind::Light3D, "3D Light1".into(), [0.0, 0.0]);
        if let Some(p) = node.param_mut("intensity") {
            p.value = Value::Float(500.0);
        }
        let mut actions = Vec::new();
        let mut auto_key = false;
        for locked in [false, true] {
            if let Some(p) = node.param_mut("intensity_lock") {
                p.value = Value::Bool(locked);
            }
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        &mut node,
                        &Format::default(),
                        &[],
                        false,
                        None,
                        &mut actions,
                        &[],
                        &[],
                        &[],
                        1,
                        &mut auto_key,
                        &HashMap::new(),
                        false,
                        None,
                        None,
                        None,
                        &crate::engine::ocio::ColourSettings::default(),
                        None,
                        None,
                        &mut Preferences::default(),
                    );
                });
            });
            // A value past the 1-5 travel survives a repaint in both states.
            assert_eq!(node.f("intensity"), 500.0);
            assert_eq!(node.b("intensity_lock"), locked);
        }
    }

    #[test]
    fn camera_tracker_hides_the_dead_reference_control() {
        // `reference` is a 2D tracker parameter. The 3D solve never reads it,
        // so it must not appear on any tab of the Camera Tracker inspector.
        for tab in 0..CAM_TRACKER_TABS.len() {
            assert!(
                !camera_tracker_param_visible("reference", "Track", tab),
                "reference leaked onto tab {tab}"
            );
        }
        // The neighbouring Track controls are unaffected.
        assert!(camera_tracker_param_visible("auto_count", "Track", 0));
        assert!(camera_tracker_param_visible("auto_sep", "Track", 0));
        assert!(camera_tracker_param_visible("points", "Track", 0));
    }

    #[test]
    fn camera_tracker_params_follow_their_tab() {
        assert!(camera_tracker_param_visible("focal", "Camera Info", 1));
        assert!(camera_tracker_param_visible("threshold_px", "Solve", 2));
        assert!(camera_tracker_param_visible("key_every", "Output", 2));
        assert!(camera_tracker_param_visible("filter_enabled", "Track Filter", 2));
        // Groups do not bleed across tabs.
        assert!(!camera_tracker_param_visible("focal", "Camera Info", 0));
        assert!(!camera_tracker_param_visible("threshold_px", "Solve", 0));
        assert!(!camera_tracker_param_visible("auto_count", "Track", 1));
        // The Export tab is custom UI, so it shows no generic rows at all.
        for group in ["Track", "Camera Info", "Solve", "Output", "Track Filter"] {
            assert!(!camera_tracker_param_visible("auto_count", group, 3));
        }
    }

    #[test]
    fn camera_tracker_tabs_are_stable_and_remembered() {
        assert_eq!(CAM_TRACKER_TABS, ["Track", "Camera", "Solve", "Export"]);
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let id = 12;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert_eq!(camera_tracker_tab(ui, id), 0);
                ui.data_mut(|data| data.insert_temp(camera_tracker_tab_id(id), 2usize));
                assert_eq!(camera_tracker_tab(ui, id), 2);
            });
        });
    }

    #[test]
    fn tracker_inspector_abort_cancels_the_active_analysis() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let id = 9;

        assert!(tracker_abort_enabled(id, Some(id)));
        assert!(!tracker_abort_enabled(id, None));
        assert!(!tracker_abort_enabled(id, Some(id + 1)));

        let screen = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(800.0, 600.0),
        );
        let draw = |events: Vec<egui::Event>, actions: &mut Vec<Action>, rect: &mut Option<egui::Rect>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    *rect = Some(tracker_abort_button(ui, actions, id, Some(id)).rect);
                });
            });
        };
        let mut actions = Vec::new();
        let mut rect = None;
        draw(Vec::new(), &mut actions, &mut rect);
        let centre = rect.expect("Abort button is laid out").center();
        let pointer = |pressed| egui::Event::PointerButton {
            pos: centre,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };

        draw(vec![egui::Event::PointerMoved(centre), pointer(true)], &mut actions, &mut rect);
        assert!(actions.is_empty(), "pressing alone must not cancel the analysis");
        draw(vec![pointer(false)], &mut actions, &mut rect);
        assert!(
            actions.iter().any(|action| matches!(action, Action::CancelTrack)),
            "inspector Abort must cancel Auto Track and Both"
        );
    }

    #[test]
    fn grade_colour_pickers_cover_every_grade_swatch() {
        for key in [
            "black_point",
            "white_point",
            "lift",
            "gain",
            "multiply",
            "offset",
            "gamma",
        ] {
            assert!(grade_color_key(key), "{} should expose a viewer picker", key);
        }
        assert!(!grade_color_key("color"));
        assert!(!grade_color_key("strength"));
    }

    #[test]
    fn grade_master_slider_shifts_rgb_without_flattening_it() {
        let mut c = [0.25_f32, 0.5, 0.75, 1.0];
        let before = grade_master_value(&c);
        assert!((before - 0.5).abs() < 1e-6);

        apply_grade_master_delta(&mut c, before, before + 0.5, 0.0, 4.0);

        assert_eq!(c, [0.75, 1.0, 1.25, 1.0]);
        assert!(
            ((c[2] - c[1]) - 0.25).abs() < 1e-6,
            "individual channel offsets must survive a master drag"
        );
    }

    #[test]
    fn grade_master_slider_clamps_each_channel_to_the_parameter_range() {
        let mut c = [3.5_f32, 3.75, 4.0, 2.0];
        let before = grade_master_value(&c);
        apply_grade_master_delta(&mut c, before, before + 2.0, 0.0, 4.0);
        assert_eq!(c, [4.0, 4.0, 4.0, 2.0]);

        let mut c = [-1.5_f32, -1.0, 0.0, -2.0];
        let before = grade_master_value(&c);
        apply_grade_master_delta(&mut c, before, before - 2.0, -2.0, 4.0);
        assert_eq!(c, [-2.0, -2.0, -2.0, -2.0]);
    }

    #[test]
    fn grade_master_slider_ignores_a_zero_delta() {
        let mut c = [1.0_f32, 2.0, 3.0, 4.0];
        let before = grade_master_value(&c);
        apply_grade_master_delta(&mut c, before, before, 0.0, 4.0);
        assert_eq!(c, [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn grade_master_slider_survives_reversed_bounds() {
        let mut c = [1.0_f32, 2.0, 3.0, 4.0];
        let before = grade_master_value(&c);
        apply_grade_master_delta(&mut c, before, before + 1.0, 10.0, 2.0);
        assert_eq!(c, [2.0, 2.0, 2.0, 4.0]);
    }

    #[test]
    fn grade_swatch_encodes_linear_values_for_display() {
        let c = [-1.0_f32, 0.5, 2.0, 0.0];
        let expected_byte = |v: f32| -> u8 {
            (crate::engine::linear_to_srgb(v).clamp(0.0, 1.0) * 255.0).round() as u8
        };
        assert_eq!(
            grade_swatch_color(&c),
            Color32::from_rgba_unmultiplied(
                expected_byte(c[0]),
                expected_byte(c[1]),
                expected_byte(c[2]),
                255
            )
        );
        assert_eq!(c, [-1.0, 0.5, 2.0, 0.0]);
    }

    #[test]
    fn grade_swatch_for_a_sampled_midtone_is_not_black() {
        // Linear 0.2 is the viewer's sRGB ~0.48 grey. Painting the raw linear
        // number directly used to turn this pick into a near-black swatch.
        let c = [0.2_f32, 0.5, 0.9, 1.0];
        let swatch = grade_swatch_color(&c);
        assert!(swatch.r() > 100, "swatch was {swatch:?}");
        assert!(swatch.g() > 150, "swatch was {swatch:?}");
        assert!(swatch.b() > 200, "swatch was {swatch:?}");
        assert_eq!(swatch.a(), 255);
        assert_eq!(c, [0.2, 0.5, 0.9, 1.0]);
    }

    #[test]
    fn grade_colour_popup_ids_are_stable_and_scoped() {
        assert_eq!(
            grade_color_popup_id(3, "lift"),
            grade_color_popup_id(3, "lift")
        );
        assert_ne!(
            grade_color_popup_id(3, "lift"),
            grade_color_popup_id(3, "gain")
        );
        assert_ne!(
            grade_color_popup_id(3, "lift"),
            grade_color_popup_id(4, "lift")
        );
    }

    #[test]
    fn keyer_colours_expose_the_viewer_picker() {
        assert!(viewer_pickable_color(NodeKind::ChromaKey, "key"));
        assert!(!viewer_pickable_color(NodeKind::ChromaKey, "tolerance"));
        assert!(viewer_pickable_color(NodeKind::Grade, "lift"));
        assert!(viewer_pickable_color(NodeKind::Speck, "color"));
        assert!(!viewer_pickable_color(NodeKind::Speck, "alphaBias"));
        assert!(!viewer_pickable_color(NodeKind::Blur, "key"));
    }

    #[test]
    fn speck_screen_type_updates_the_screen_colour() {
        let mut node = Node::new(1, NodeKind::Speck, "Speck1".into(), [0.0, 0.0]);
        assert_eq!(node.c("color"), [0.0, 0.0, 1.0, 1.0]);

        assert!(apply_speck_screen_colour(&mut node, 0, 12, false));
        assert_eq!(node.c("color"), [0.0, 1.0, 0.0, 1.0]);

        assert!(apply_speck_screen_colour(&mut node, 1, 12, false));
        assert_eq!(node.c("color"), [0.0, 0.0, 1.0, 1.0]);

        assert!(!apply_speck_screen_colour(&mut node, 2, 12, false));
        assert_eq!(node.c("color"), [0.0, 0.0, 1.0, 1.0]);

        assert!(apply_speck_screen_colour(&mut node, 0, 12, true));
        assert_eq!(node.c("color"), [0.0, 1.0, 0.0, 1.0]);
        assert!(node.param("color").unwrap().is_animated());
    }

    #[test]
    fn literal_edits_clear_an_active_expression() {
        let mut p = Param::float("x", "X", 0.0, 0.0, 1.0);
        p.expression = Some("frame".into());
        let before = p.value.clone();
        p.value = Value::Float(0.5);

        assert!(auto_key_edit(&mut p, 4, true, &before));

        assert_eq!(p.expression, None);
        assert_eq!(p.key_at(4.0).unwrap().value, Value::Float(0.5));
    }

    #[test]
    fn expression_editor_state_can_be_opened_from_a_value_menu() {
        let ctx = egui::Context::default();
        let node_id = 7;

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                open_expression_editor(
                    ui,
                    node_id,
                    "radius",
                    "frame * 2",
                    ExpressionLanguage::Native,
                );
            });
        });

        let state = ctx.data(|d| {
            d.get_temp::<ExpressionEditorState>(expression_editor_id())
                .unwrap()
        });
        assert!(state.open);
        assert_eq!(state.node, Some(node_id));
        assert_eq!(state.key, "radius");
        assert_eq!(state.text, "frame * 2");
    }

    #[test]
    fn expression_editor_draws_without_changing_the_authored_value() {
        let ctx = egui::Context::default();
        crate::ui::theme::install(&ctx);
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Blur, [0.0, 0.0]);
        ctx.data_mut(|d| {
            d.insert_temp(
                expression_editor_id(),
                ExpressionEditorState {
                    open: true,
                    node: Some(id),
                    key: "radius".into(),
                    text: "clamp(frame, 0, 10)".into(),
                    error: None,
                    language: ExpressionLanguage::Native,
                },
            );
        });
        let mut changed = false;

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            show_expression_editor(ctx, &mut project, &mut changed);
        });

        assert!(!changed);
        assert_eq!(
            project
                .graph
                .node(id)
                .unwrap()
                .param("radius")
                .unwrap()
                .expression,
            None
        );
    }

    #[test]
    fn expression_editor_draws_python_expressions() {
        let ctx = egui::Context::default();
        crate::ui::theme::install(&ctx);
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Blur, [0.0, 0.0]);
        ctx.data_mut(|d| {
            d.insert_temp(
                expression_editor_id(),
                ExpressionEditorState {
                    open: true,
                    node: Some(id),
                    key: "radius".into(),
                    text: "frame * 2".into(),
                    error: None,
                    language: ExpressionLanguage::Python,
                },
            );
        });
        let mut changed = false;

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            show_expression_editor(ctx, &mut project, &mut changed);
        });

        assert!(!changed);
        let state = ctx.data(|d| {
            d.get_temp::<ExpressionEditorState>(expression_editor_id())
                .unwrap()
        });
        assert_eq!(state.language, ExpressionLanguage::Python);
        assert_eq!(
            project
                .graph
                .node(id)
                .unwrap()
                .param("radius")
                .unwrap()
                .expression,
            None
        );
    }

    #[test]
    fn animation_presets_generate_snippets_for_both_languages() {
        let points = Param::points(
            "points",
            "Grid Points",
            crate::model::node::grid_warp_points(3, 3),
        );
        let radius = Param::float("radius", "Radius", 10.0, 0.0, 100.0);
        assert_eq!(
            animation_preset_snippet(ExpressionLanguage::Native, AnimationPreset::Wiggle, &points),
            "wiggle(3, 0.02, 1, 0.5)"
        );
        assert_eq!(
            animation_preset_snippet(ExpressionLanguage::Native, AnimationPreset::Wiggle, &radius),
            "wiggle(3, 10, 1, 0.5)"
        );
        assert_eq!(
            animation_preset_snippet(ExpressionLanguage::Python, AnimationPreset::Time, &radius),
            "time"
        );
        assert_eq!(
            animation_preset_snippet(
                ExpressionLanguage::Native,
                AnimationPreset::PingPong,
                &radius
            ),
            "loopOut(\"pingpong\")"
        );
        assert_eq!(
            animation_preset_snippet(
                ExpressionLanguage::Python,
                AnimationPreset::Continue,
                &radius
            ),
            "loopOut(\"continue\")"
        );
    }

    #[test]
    fn wave_preset_generates_live_python_axis_expression() {
        let points = Param::points(
            "points",
            "Grid Points",
            crate::model::node::grid_warp_points(3, 3),
        );
        let snippet = animation_preset_snippet(
            ExpressionLanguage::Native,
            AnimationPreset::Wave,
            &points,
        );
        assert_eq!(snippet, crate::model::node::grid_wave_expression());
        assert!(snippet.starts_with("[(x + ("));
        assert!(snippet.contains("thisnode[\"wave_axis\"] != 2"));
        assert!(snippet.contains("thisnode[\"wave_axis\"] != 1"));
        assert!(snippet.contains(" for x, y, f in value]"));
    }

    #[test]
    fn text_parameters_are_keyed_by_auto_key() {
        let mut p = Param::text("text", "Text", "before");
        let before = p.value.clone();
        p.value = Value::Text("after".into());

        assert!(auto_key_edit(&mut p, 4, true, &before));

        assert!(p.is_animated());
        assert_eq!(p.key_at(4.0).unwrap().value, Value::Text("after".into()));
        assert_eq!(p.key_at(4.0).unwrap().interp, crate::model::Interp::Constant);
    }

    #[test]
    fn solve_controls_keep_a_stable_widget_rect() {
        // Regression for the 2026-12-08 crash: Solve Camera and Cancel Solve
        // used two different call sites, and the solve progress bar used an
        // infinite width. Keep one call site and finite widget geometry.
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(800.0, 600.0),
        );
        let mut rect = None;

        let draw = |events: Vec<egui::Event>, busy: bool, rect: &mut Option<egui::Rect>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let label = if busy { "Cancel Solve" } else { "Solve Camera" };
                        *rect = Some(ui.add(egui::Button::new(label).small()).rect);
                        ui.add(
                            egui::ProgressBar::new(0.5)
                                .desired_width(finite_full_width(ui)),
                        );
                    });
                });
            });
        };

        draw(Vec::new(), false, &mut rect);
        let centre = rect.expect("Solve button was laid out").center();
        let pointer = |pressed| egui::Event::PointerButton {
            pos: centre,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };

        draw(vec![egui::Event::PointerMoved(centre)], false, &mut rect);
        draw(vec![pointer(true)], false, &mut rect);
        draw(vec![pointer(false)], false, &mut rect);
        // Solve starts on release; the next frame swaps only the label.
        draw(Vec::new(), true, &mut rect);
        assert!(rect.is_some());
    }

    #[test]
    fn fileout_inspector_render_button_targets_that_node() {
        fn find_text(shape: &egui::Shape, label: &str, out: &mut Option<egui::Pos2>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    if out.is_none() {
                        *out = Some(t.pos + t.galley.size() * 0.5);
                    }
                }
                egui::Shape::Vec(v) => {
                    for s in v {
                        find_text(s, label, out);
                    }
                }
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let mut node = Node::new(1, NodeKind::FileOut, "FileOut1".into(), [0.0, 0.0]);
        let mut auto_key = false;
        let mut actions = Vec::new();
        let mut centre: Option<egui::Pos2> = None;
        let mut draw = |events: Vec<egui::Event>,
                    actions: &mut Vec<Action>,
                    centre: &mut Option<egui::Pos2>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(800.0, 900.0),
                )),
                events,
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        &mut node,
                        &Format::default(),
                        &[],
                        false,
                        None,
                        actions,
                        &[],
                        &[],
                        &[],
                        1,
                        &mut auto_key,
                        &HashMap::new(),
                        false,
                        None,
                        None,
                        None,
                        &crate::engine::ocio::ColourSettings::default(),
                        None,
                        None,
                        &mut Preferences::default(),
                    );
                });
            });
            for clipped in &output.shapes {
                find_text(&clipped.shape, "Render", &mut *centre);
            }
        };
        draw(Vec::new(), &mut actions, &mut centre);
        let button_centre = centre.expect("FileOut inspector must draw a Render button");
        let pointer = |pressed| egui::Event::PointerButton {
            pos: button_centre,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            vec![egui::Event::PointerMoved(button_centre), pointer(true)],
            &mut actions,
            &mut centre,
        );
        eprintln!("after press: {} actions", actions.len());
        draw(vec![pointer(false)], &mut actions, &mut centre);
        eprintln!("after release: {} actions", actions.len());
        assert!(
            actions.iter().any(|a| matches!(a, Action::RenderNode(1))),
            "Render button must target the FileOut being edited"
        );
    }
    #[test]
    fn contrast_lum_manual_value_survives_the_narrow_slider() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let mut node = Node::new(1, NodeKind::ContrastLum, "ContrastLum1".into(), [0.0, 0.0]);
        node.param_mut("contrast").unwrap().value = Value::Float(2.0);
        let mut actions = Vec::new();
        let mut auto_key = false;
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(360.0, 900.0),
                )),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        &mut node,
                        &Format::default(),
                        &[],
                        false,
                        None,
                        &mut actions,
                        &[],
                        &[],
                        &[],
                        1,
                        &mut auto_key,
                        &HashMap::new(),
                        false,
                        None,
                        None,
                        None,
                        &crate::engine::ocio::ColourSettings::default(),
                        None,
                        None,
                        &mut Preferences::default(),
                    );
                });
            });
        }
        assert_eq!(node.param("contrast").unwrap().value.as_f32(), 2.0);
    }

    #[test]
    fn fbx_import_writes_camera_transform_and_lens_keys() {
        use crate::engine::fbx::{FbxCameraImport, FbxCameraSample};
        let mut node = Node::new(1, NodeKind::Camera3D, "Cam".into(), [0.0, 0.0]);
        let import = FbxCameraImport {
            name: "Model::Cam".into(),
            summary: "test".into(),
            samples: vec![
                FbxCameraSample {
                    frame: 1,
                    translate: [1.0, 2.0, 3.0],
                    rotate: [0.0, 10.0, 0.0],
                    focal: 35.0,
                    aperture: 24.0,
                },
                FbxCameraSample {
                    frame: 10,
                    translate: [4.0, 5.0, 6.0],
                    rotate: [0.0, 20.0, 0.0],
                    focal: 50.0,
                    aperture: 24.0,
                },
            ],
        };
        apply_fbx_camera(&mut node, &import);
        let x = node.param("translate_x").unwrap();
        assert_eq!(x.keys.len(), 2);
        assert_eq!(x.keys[0].frame, 1.0);
        assert_eq!(x.keys[1].frame, 10.0);
        assert!((x.keys[1].value.as_f32() - 4.0).abs() < 1e-6);
        assert_eq!(node.param("focal").unwrap().keys.len(), 2);
        assert!((node.param("aperture").unwrap().value.as_f32() - 24.0).abs() < 1e-6);
    }

    #[test]
    fn generic_nodes_get_drawers_except_file_and_viewer_nodes() {
        assert!(node_has_drawers(NodeKind::Transform));
        assert!(node_has_drawers(NodeKind::Blur));
        assert!(!node_has_drawers(NodeKind::Viewer));
        assert!(!node_has_drawers(NodeKind::FileIn));
        assert!(!node_has_drawers(NodeKind::FileOut));

        fn collect_text(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => {
                    for s in v {
                        collect_text(s, out);
                    }
                }
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let mut node = Node::new(2, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);
        let node_id = node.id;
        let mut auto_key = false;
        let mut prefs = Preferences::default();
        let mut draw = |ctx: &egui::Context| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(360.0, 900.0),
                )),
                ..Default::default()
            };
            let mut actions = Vec::new();
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        &mut node,
                        &Format::default(),
                        &[],
                        false,
                        None,
                        &mut actions,
                        &[],
                        &[],
                        &[],
                        1,
                        &mut auto_key,
                        &HashMap::new(),
                        false,
                        None,
                        None,
                        None,
                        &crate::engine::ocio::ColourSettings::default(),
                        None,
                        None,
                        &mut prefs,
                    );
                });
            })
        };
        let output = draw(&ctx);
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        assert!(texts.iter().any(|t| t == "Translate X"));
        assert!(!texts.iter().any(|t| t == "Wrap Edges"));

        ctx.data_mut(|data| data.insert_temp(drawer_group_id(node_id, "Options"), true));
        let output = draw(&ctx);
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        assert!(texts.iter().any(|t| t == "Wrap Edges"));
    }

    #[test]
    fn each_drawer_draws_its_own_link_toggle() {
        fn collect_text(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => {
                    for s in v {
                        collect_text(s, out);
                    }
                }
                _ => {}
            }
        }
        fn link_toggles(kind: NodeKind, name: &str) -> usize {
            let ctx = egui::Context::default();
            crate::ui::theme::install_fonts(&ctx);
            crate::ui::theme::install(&ctx);
            let mut node = Node::new(11, kind, name.into(), [0.0, 0.0]);
            let mut auto_key = false;
            let mut actions = Vec::new();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(360.0, 900.0),
                )),
                ..Default::default()
            };
            let mut prefs = Preferences::default();
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        &mut node,
                        &Format::default(),
                        &[],
                        false,
                        None,
                        &mut actions,
                        &[],
                        &[],
                        &[],
                        1,
                        &mut auto_key,
                        &HashMap::new(),
                        false,
                        None,
                        None,
                        None,
                        &crate::engine::ocio::ColourSettings::default(),
                        None,
                        None,
                        &mut prefs,
                    );
                });
            });
            let mut texts = Vec::new();
            for clipped in &output.shapes {
                collect_text(&clipped.shape, &mut texts);
            }
            texts.iter().filter(|t| t.as_str() == "Link X/Y").count()
        }

        // Translate, Scale and Pivot each get a toggle in their own header.
        assert_eq!(link_toggles(NodeKind::Transform, "Transform1"), 3);
        // Nothing to link on a single-control node.
        assert_eq!(link_toggles(NodeKind::Noise, "Noise1"), 0);
    }

    #[test]
    fn material_3d_sockets_sit_inside_their_drawers() {
        fn collect_text(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => {
                    for s in v {
                        collect_text(s, out);
                    }
                }
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let mut node = Node::new(12, NodeKind::Material3D, "Material1".into(), [0.0, 0.0]);
        // A wired A plate: the row shows the source name in the combo.
        node.inputs[MATERIAL_CUTOFF_SLOT] = Some(99);
        let mut auto_key = false;
        let mut actions = Vec::new();
        let candidates = vec![(99, "Cutout Plate".to_string())];
        let mut prefs = Preferences::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(360.0, 1400.0),
            )),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show(
                    ui,
                    &mut node,
                    &Format::default(),
                    &candidates,
                    false,
                    None,
                    &mut actions,
                    &[],
                    &[],
                    &[],
                    1,
                    &mut auto_key,
                    &HashMap::new(),
                    false,
                    None,
                    None,
                    None,
                    &crate::engine::ocio::ColourSettings::default(),
                    None,
                    None,
                    &mut prefs,
                );
            });
        });
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        // One channel row per socket, each inside the drawer of its control.
        for label in ["Color", "Metal", "Rough", "A", "DISP"] {
            assert!(
                texts.iter().any(|t| t == label),
                "missing {label} socket row"
            );
        }
        assert!(
            texts.iter().any(|t| t == "Cutout Plate"),
            "the wired A plate is named in its row"
        );
        // The flat Inputs list would duplicate the rows, so it is not drawn.
        assert!(!texts.iter().any(|t| t == "INPUTS"));
    }

    #[test]
    fn inspector_hides_animation_buttons_for_file_io_and_viewer() {
        fn collect_text(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => {
                    for s in v {
                        collect_text(s, out);
                    }
                }
                _ => {}
            }
        }
        fn render_texts(kind: NodeKind, name: &str) -> Vec<String> {
            let ctx = egui::Context::default();
            crate::ui::theme::install_fonts(&ctx);
            crate::ui::theme::install(&ctx);
            let mut node = Node::new(7, kind, name.into(), [0.0, 0.0]);
            let mut auto_key = false;
            let mut actions = Vec::new();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(360.0, 900.0),
                )),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        &mut node,
                        &Format::default(),
                        &[],
                        false,
                        None,
                        &mut actions,
                        &[],
                        &[],
                        &[],
                        1,
                        &mut auto_key,
                        &HashMap::new(),
                        false,
                        None,
                        None,
                        None,
                        &crate::engine::ocio::ColourSettings::default(),
                        None,
                        None,
                        &mut Preferences::default(),
                    );
                });
            });
            let mut texts = Vec::new();
            for clipped in &output.shapes {
                collect_text(&clipped.shape, &mut texts);
            }
            texts
        }

        for (kind, name) in [
            (NodeKind::FileOut, "FileOut1"),
            (NodeKind::FileIn, "FileIn1"),
            (NodeKind::Viewer, "Viewer1"),
        ] {
            let texts = render_texts(kind, name);
            assert!(!texts.iter().any(|t| t == "AutoKey"), "{kind:?}");
            assert!(!texts.iter().any(|t| t == "Key All"), "{kind:?}");
            assert!(!texts.iter().any(|t| t == "Clear Keys"), "{kind:?}");
        }
        assert!(!render_texts(NodeKind::FileOut, "FileOut1")
            .iter()
            .any(|t| t == "Viewer"));
        let grade = render_texts(NodeKind::Grade, "Grade1");
        assert!(grade.iter().any(|t| t == "AutoKey"));
        assert!(grade.iter().any(|t| t == "Key All"));
    }

    #[test]
    fn parameter_tooltips_follow_the_preference() {
        let p = Param::float("focal", "Focal Length (mm)", 50.0, 1.0, 1000.0);
        let off = parameter_tooltip(NodeKind::Camera3D, &p, false);
        assert!(off.starts_with("Click to reset"));
        assert!(!off.contains("field of view"));
        let on = parameter_tooltip(NodeKind::Camera3D, &p, true);
        assert!(on.contains("field of view"));
        assert!(on.contains("Click to reset"));
    }

    #[test]
    fn camera3d_inspector_folds_lens_distortion_and_backdrop_by_default() {
        fn collect_text(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => {
                    for s in v {
                        collect_text(s, out);
                    }
                }
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let mut node = Node::new(1, NodeKind::Camera3D, "Camera3D1".into(), [0.0, 0.0]);
        let node_id = node.id;
        let mut auto_key = false;
        let mut prefs = Preferences::default();

        let mut draw = |ctx: &egui::Context| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(360.0, 900.0),
                )),
                ..Default::default()
            };
            let mut actions = Vec::new();
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        &mut node,
                        &Format::default(),
                        &[],
                        false,
                        None,
                        &mut actions,
                        &[],
                        &[],
                        &[],
                        1,
                        &mut auto_key,
                        &HashMap::new(),
                        false,
                        None,
                        None,
                        None,
                        &crate::engine::ocio::ColourSettings::default(),
                        None,
                        None,
                        &mut prefs,
                    );
                });
            })
        };

        let output = draw(&ctx);
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        assert!(texts.iter().any(|t| t.contains("Translate")));
        assert!(texts.iter().any(|t| t.contains("Lens")));
        assert!(texts.iter().any(|t| t.contains("Distortion")));
        assert!(texts.iter().any(|t| t.contains("Backdrop")));
        assert!(!texts.iter().any(|t| t == "Focal Length (mm)"));
        assert!(!texts.iter().any(|t| t == "Radial K1"));

        ctx.data_mut(|data| data.insert_temp(drawer_group_id(node_id, "Lens"), true));
        let output = draw(&ctx);
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        assert!(texts.iter().any(|t| t == "Focal Length (mm)"));
        assert!(!texts.iter().any(|t| t == "Radial K1"));
    }

    #[test]
    fn placed_3d_objects_use_scale_lock_instead_of_link_xy() {
        for (i, kind) in [
            NodeKind::Camera3D,
            NodeKind::Projector3D,
            NodeKind::Card3D,
            NodeKind::Text3D,
            NodeKind::Light3D,
            NodeKind::Model3D,
            NodeKind::Particle3D,
        ]
        .into_iter()
        .enumerate()
        {
            let node = Node::new(i as u64 + 1, kind, format!("{kind:?}1"), [0.0, 0.0]);
            assert!(!xy_link_supported(kind), "{kind:?} must not offer Link X/Y");
            assert!(node_has_scale_lock(kind), "{kind:?} must offer Lock Scale");
            assert_eq!(
                node.param("lock_scale").map(|p| p.value.as_bool()),
                Some(false),
                "{kind:?} must persist an unlocked scale by default"
            );
            assert!(!has_linkable_xy_controls(&node));
            assert!(linkable_drawer_groups(&node).is_empty());
        }
        let transform = Node::new(9, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);
        assert!(xy_link_supported(NodeKind::Transform));
        assert!(has_linkable_xy_controls(&transform));
    }

    #[test]
    fn vdb_file_picker_applies_detected_sequence_settings() {
        use std::fs;
        use std::path::PathBuf;

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data")
            .join(format!("vdb-picker-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for n in 0..=2 {
            fs::write(dir.join(format!("fuel_{}.vdb", n)), b"vdb").unwrap();
        }

        let picked = dir.join("fuel_1.vdb");
        let sequence = crate::engine::sequence::Sequence::detect(&picked).unwrap();
        let mut node = Node::new(1, NodeKind::VdbIn, "VdbIn1".into(), [0.0, 0.0]);
        node.param_mut("path").unwrap().value = Value::Text(sequence.pattern.clone());
        apply_vdb_sequence(&mut node, &sequence);

        assert_eq!(node.t("path"), sequence.pattern);
        assert!(node.b("sequence"));
        assert_eq!(node.i("seq_first"), 0);
        assert_eq!(node.i("seq_last"), 2);
        assert_eq!(node.i("seq_step"), 1);
        assert_eq!(node.i("seq_start"), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn info_window_absorbs_in_panel_explanations() {
        let cases = [
            (NodeKind::Switch, "holds stepwise"),
            (NodeKind::Retime, "Click the curve to add a point"),
            (NodeKind::Roto, "FRONT composites over BACK"),
            (NodeKind::GridWarp, "Edit the red mesh directly in the viewer"),
            (NodeKind::VdbIn, "Imported VDBs carry their own units"),
            (NodeKind::Grade, "shifts R, G and B together"),
            (NodeKind::Model3D, "Uniform Scale links Scale X, Y and Z"),
            (
                NodeKind::Cryptomatte,
                "Objects accepts manifest names or 8-digit hex IDs",
            ),
            (NodeKind::Scene3D, "CAM selects the lens"),
            (NodeKind::FileOut, "Frame rate affects movie output only"),
        ];
        for (kind, needle) in cases {
            let node = Node::new(1, kind, format!("{kind:?}1"), [0.0, 0.0]);
            let text = node_info_text(&node);
            assert!(
                text.contains(needle),
                "Info text for {kind:?} is missing: {needle}"
            );
            assert!(
                text.contains("right-click a value to edit"),
                "Info text for {kind:?} is missing the shared expression hint"
            );
        }
    }

}
