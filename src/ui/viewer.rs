use std::time::{Duration, Instant};

use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::engine::{self, ops, AlphaState, Image, TrackDirection};
use crate::gpu::{Frame as GpuFrame, GpuPreview};
use crate::model::{ExpressionLanguage, Interp, MaskPoint, Node, NodeId, NodeKind, Value};
use crate::ui::{
    params::{auto_key_edit, open_expression_editor},
    theme, Action, ColorPickerTarget,
};

// Visual radii: green control points are only slightly larger than the red
// feather tips, while hit radii stay generous so a near miss does not pan.
const MASK_POINT_RADIUS: f32 = 3.2;
const MASK_FEATHER_RADIUS: f32 = 2.5;
const MASK_POINT_HIT: f32 = 11.0;
const MASK_FEATHER_HIT: f32 = 9.0;
const MASK_HANDLE_HIT: f32 = 7.0;

/// Visual radii and colours for the Transform gizmo. The handles are larger
/// than the mask handles because they are meant to be grabbed while the
/// viewer is zoomed out. Hit radii stay generous even though the painted
/// handles were halved: a small visible dot can still have a comfortable grab
/// area.
const TRANSFORM_HANDLE_HIT: f32 = 14.0;
const TRANSFORM_RING_HIT: f32 = 9.0;
/// Painted size, not hit size. The overlay used to dominate the image: a
/// 140 px ring and 9 px squares on a 1080p plate. Both are halved so the
/// gizmo stays out of the way while the hit radii above are unchanged.
const TRANSFORM_HANDLE_SIZE: f32 = 4.5;
const TRANSFORM_ROTATE_RADIUS: f32 = 2.5;
const TRANSFORM_CROSS_ARM: f32 = 3.5;
/// The gizmo is now a direct-manipulation tool: a left press hooks the
/// grabbed handle to the cursor and it follows exactly until release. Damping
/// was the bug — small pointer motions produced smaller parameter changes, so
/// the handle never arrived where the mouse went. Only the explicit Ctrl/Cmd
/// fine mode interpolates towards the pointer target; normal drags are 1:1.
const TRANSFORM_FINE_DAMPING: f32 = 0.3;
const TRANSFORM_MOVE: Color32 = Color32::from_rgb(96, 208, 232);
const TRANSFORM_ROTATE: Color32 = Color32::from_rgb(242, 176, 72);
const TRANSFORM_SCALE: Color32 = Color32::from_rgb(122, 208, 122);

/// The Relight2D lamp is a single cyan dot on the image border. It uses the
/// same generous hit radius as a Transform handle so it stays grabbable when
/// the viewer is zoomed out.
const RELIGHT_HANDLE_HIT: f32 = 14.0;
const RELIGHT_HANDLE_RADIUS: f32 = 7.0;
const RELIGHT_HANDLE_COLOR: Color32 = Color32::from_rgb(10, 224, 224);

/// Corner Pin shows only the four destination corners and their quadrilateral.
/// The hit radius is deliberately generous: the painted dot stays small while
/// the viewer is zoomed out, but the point must still be easy to grab.
const CORNER_PIN_HANDLE_HIT: f32 = 14.0;
const CORNER_PIN_HANDLE_RADIUS: f32 = 5.0;
const CORNER_PIN_KEYS: [&str; 4] = ["tl", "tr", "br", "bl"];
const CORNER_PIN_LABELS: [&str; 4] = ["TL", "TR", "BR", "BL"];

/// The Crop guide follows slider edits and then fades out by itself. Keeping
/// it transient avoids a permanent grey frame over every comp with a Crop.
const CROP_OVERLAY_HOLD: Duration = Duration::from_millis(450);

/// Channel choices shared by the Viewer toolbar and the Viewers menu. Opaque
/// RGB is listed first because it is the mode artists expect from an RGB
/// label; RGBA remains the default channel index so existing views keep their
/// current behaviour.
pub const VIEWER_CHANNELS: &[(usize, &str)] = &[
    (engine::DISPLAY_CHANNEL_RGB, "RGB"),
    (engine::DISPLAY_CHANNEL_RGBA, "RGBA"),
    (engine::DISPLAY_CHANNEL_R, "R"),
    (engine::DISPLAY_CHANNEL_G, "G"),
    (engine::DISPLAY_CHANNEL_B, "B"),
    (engine::DISPLAY_CHANNEL_A, "A"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransformHandle {
    Move,
    Rotate,
    ScaleX,
    ScaleY,
    ScaleAll,
}

/// Evaluated Transform values used by the gizmo. Expressions and animation
/// resolve to these numbers before the overlay is drawn, so the handles sit on
/// the image the renderer actually produced.
#[derive(Clone, Copy, Debug)]
pub struct TransformGizmoValues {
    pub x: f32,
    pub y: f32,
    pub angle: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub center_x: f32,
    pub center_y: f32,
}

impl TransformGizmoValues {
    pub fn from_node(node: &Node) -> Self {
        let get = |key: &str, fallback: f32| {
            node.param(key)
                .map(|p| p.value_at(0.0).as_f32())
                .unwrap_or(fallback)
        };
        TransformGizmoValues {
            x: get("x", 0.0),
            y: get("y", 0.0),
            angle: get("angle", 0.0),
            scale_x: get("scale_x", 1.0),
            scale_y: get("scale_y", 1.0),
            center_x: get("center_x", 0.5),
            center_y: get("center_y", 0.5),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct TransformDrag {
    kind: TransformHandle,
    origin: Pos2,
    pivot: Pos2,
    /// Values at press. Drag math is absolute from this seed so the grabbed
    /// handle lands exactly under the pointer on every mouse move.
    start: TransformGizmoValues,
    /// Live values, used only to paint the overlay during the gesture.
    values: TransformGizmoValues,
    /// Pointer angle at press, kept for the rotation delta.
    last_pointer_angle: f32,
}

/// Evaluated Relight2D lamp position. Expressions and keys resolve to these
/// numbers before the overlay is drawn, so the dot matches the rendered light.
#[derive(Clone, Copy, Debug)]
pub struct RelightGizmoValues {
    pub x: f32,
    pub y: f32,
}

impl RelightGizmoValues {
    pub fn from_node(node: &Node) -> Self {
        let get = |key: &str, fallback: f32| {
            node.param(key)
                .map(|p| p.value_at(0.0).as_f32())
                .unwrap_or(fallback)
        };
        RelightGizmoValues {
            x: get("light_x", 1.0),
            y: get("light_y", 0.62),
        }
    }
}

/// Affine mapping between a node's authored image space and the image shown
/// in the viewer. A Roto spline is stored in the node's own space, but the
/// artist draws it over whatever the Viewer currently displays. When those
/// formats differ — for example a portrait plate transformed and composited
/// into a landscape comp — the overlay has to convert between the two.
#[derive(Clone, Copy, Debug)]
pub struct EditSpaceMap {
    /// Rows of the linear part, mapping source coordinates to viewer space.
    a: [[f32; 2]; 2],
    b: [f32; 2],
}

impl EditSpaceMap {
    pub fn identity() -> Self {
        Self {
            a: [[1.0, 0.0], [0.0, 1.0]],
            b: [0.0, 0.0],
        }
    }

    pub fn is_identity(self) -> bool {
        self.a == [[1.0, 0.0], [0.0, 1.0]] && self.b == [0.0, 0.0]
    }

    pub fn to_viewer(self, p: [f32; 2]) -> [f32; 2] {
        [
            self.a[0][0] * p[0] + self.a[0][1] * p[1] + self.b[0],
            self.a[1][0] * p[0] + self.a[1][1] * p[1] + self.b[1],
        ]
    }

    pub fn to_node(self, p: [f32; 2]) -> [f32; 2] {
        self.inverse().to_viewer(p)
    }

    /// Transform an offset such as a Bezier handle without adding translation.
    pub fn to_viewer_vector(self, v: [f32; 2]) -> [f32; 2] {
        [
            self.a[0][0] * v[0] + self.a[0][1] * v[1],
            self.a[1][0] * v[0] + self.a[1][1] * v[1],
        ]
    }

    fn inverse(self) -> Self {
        let det = self.a[0][0] * self.a[1][1] - self.a[0][1] * self.a[1][0];
        if det.abs() < 1e-6 {
            return Self::identity();
        }
        let ia = [
            [self.a[1][1] / det, -self.a[0][1] / det],
            [-self.a[1][0] / det, self.a[0][0] / det],
        ];
        let ib = [
            -(ia[0][0] * self.b[0] + ia[0][1] * self.b[1]),
            -(ia[1][0] * self.b[0] + ia[1][1] * self.b[1]),
        ];
        Self { a: ia, b: ib }
    }

    /// Return `outer` applied after `self`.
    pub fn then(self, outer: Self) -> Self {
        let a = [
            [
                outer.a[0][0] * self.a[0][0] + outer.a[0][1] * self.a[1][0],
                outer.a[0][0] * self.a[0][1] + outer.a[0][1] * self.a[1][1],
            ],
            [
                outer.a[1][0] * self.a[0][0] + outer.a[1][1] * self.a[1][0],
                outer.a[1][0] * self.a[0][1] + outer.a[1][1] * self.a[1][1],
            ],
        ];
        let b = [
            outer.a[0][0] * self.b[0] + outer.a[0][1] * self.b[1] + outer.b[0],
            outer.a[1][0] * self.b[0] + outer.a[1][1] * self.b[1] + outer.b[1],
        ];
        Self { a, b }
    }

    /// Transform node output to the next node, both in normalized image space.
    pub fn transform(
        size: [f32; 2],
        x: f32,
        y: f32,
        angle_deg: f32,
        scale_x: f32,
        scale_y: f32,
        center_x: f32,
        center_y: f32,
    ) -> Self {
        let angle = angle_deg.to_radians();
        let (sin, cos) = angle.sin_cos();
        let sx = scale_x.abs().max(0.001);
        let sy = scale_y.abs().max(0.001);
        let a = [[sx * cos, -sy * sin], [sx * sin, sy * cos]];
        let o = [center_x * size[0], center_y * size[1]];
        let b = [
            (o[0] - (a[0][0] * o[0] + a[0][1] * o[1]) + x) / size[0].max(1.0),
            (o[1] - (a[1][0] * o[0] + a[1][1] * o[1]) + y) / size[1].max(1.0),
        ];
        Self { a, b }
    }

    /// Convert normalized coordinates when the next node renders at a different
    /// pixel size while sampling the source at the same pixel position (Merge
    /// crops, Viewer pass-through, etc.).
    pub fn resize(from: [f32; 2], to: [f32; 2]) -> Self {
        Self {
            a: [
                [from[0].max(1.0) / to[0].max(1.0), 0.0],
                [0.0, from[1].max(1.0) / to[1].max(1.0)],
            ],
            b: [0.0, 0.0],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverlayDrag {
    Point(usize),
    InHandle(usize),
    OutHandle(usize),
    Feather(usize),
    TrackPoint(usize),
    PatternSize(usize),
    SearchSize(usize),
    RotoShapeRotate,
    RotoShapeScale,
    RotoShapeTranslate,
    RampStart,
    RampEnd,
    CornerPin(usize),
}

/// Evaluated Corner Pin corners in the node's normalised output space. The
/// renderer resolves keys and expressions before warping, so the gizmo must
/// use those same values instead of the raw stored parameters.
#[derive(Clone, Copy, Debug)]
pub struct CornerPinGizmoValues {
    pub corners: [[f32; 2]; 4],
}

impl CornerPinGizmoValues {
    pub fn from_node(node: &Node) -> Self {
        Self {
            corners: [
                node.v2("tl"),
                node.v2("tr"),
                node.v2("br"),
                node.v2("bl"),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RotoShapeHandle {
    Rotate,
    Scale,
    Translate,
}

/// Drag seed for a Rectangle/Ellipse centre-based rotate, uniform-scale or
/// translate handle. Angles, radii and the press point are captured on press
/// so the first move does not snap the item.
#[derive(Clone, Copy, Debug)]
struct RotoShapeDrag {
    kind: RotoShapeHandle,
    center: Pos2,
    start_angle: f32,
    start_rotate: f32,
    start_radius: f32,
    start_scale: [f32; 2],
    start_pointer: Pos2,
    start_translate: [f32; 2],
}

/// One GridWarp point drag. The evaluated overlay and the authored mesh can
/// differ while an expression is active, so the drag stores both the displayed
/// start position and the stored start position. The difference is applied as
/// a delta; writing the displayed position back would bake the animation into
/// the mesh and make each drag compound the offset.
#[derive(Clone, Copy, Debug)]
struct GridDrag {
    index: usize,
    start: [f32; 2],
    raw_start: [f32; 2],
}

#[derive(Clone, Debug)]
pub struct ViewerState {
    pub zoom: f32,
    pub pan: Vec2,
    pub fit: bool,
    pub channel: usize,
    /// Alpha convention of the last displayed image, mirrored from `Image`.
    pub alpha_state: AlphaState,
    pub exposure: f32,
    pub gamma: f32,
    pub lut: bool,
    pub checker: bool,
    pub image_rect: Rect,
    pub canvas_rect: Rect,
    /// True while the A/B wipe handle is being dragged on screen.
    pub wipe_dragging: bool,
    /// Last canonical display size. Tracking this (rather than the texture
    /// size) keeps proxy/full swaps from changing the displayed rectangle.
    last_size: [usize; 2],
    overlay_drag: Option<OverlayDrag>,
    /// Selected green points, paired with their mask so a change of overlay
    /// cannot apply C/Z to unrelated point indices.
    mask_selection: Option<(NodeId, Vec<usize>)>,
    /// Origin of a Shift-drag rubber-band selection in viewer screen space.
    mask_marquee_origin: Option<Pos2>,
    /// Live rectangle while the rubber band is being dragged.
    mask_marquee: Option<Rect>,
    /// Press point and live rectangle for an armed colour-picker area sample.
    color_pick_origin: Option<Pos2>,
    color_pick_rect: Option<Rect>,
    /// GridWarp point currently being dragged in the viewer.
    grid_drag: Option<GridDrag>,
    /// Last selected GridWarp point, paired with its node.
    grid_selection: Option<(NodeId, usize)>,
    /// Active Roto paint stroke: node and last normalised pointer position.
    roto_paint: Option<(NodeId, [f32; 2])>,
    /// Active Roto Brush constraint stroke. Kept separate from `roto_paint`
    /// because the two tools have different stroke tables and snapping rules.
    roto_brush_paint: Option<(NodeId, [f32; 2])>,
    /// Transform currently showing a gizmo. Its zoom is pinned after the
    /// first frame so parameter edits cannot snap the viewer back to Fit.
    transform_focus: Option<NodeId>,
    /// Set when a Transform gizmo first appears while Fit is on. The fit zoom
    /// is computed once, then Fit is released and zoom/pan stay put.
    transform_fit_pending: bool,
    /// Set when an inspector parameter edit should keep the current Fit scale
    /// instead of recomputing it after the rebuild.
    fit_pin_pending: bool,
    /// Transform handle currently being dragged.
    transform_drag: Option<(NodeId, TransformDrag)>,
    /// Relight2D border light currently being dragged.
    relight_drag: Option<NodeId>,
    /// Roto Rectangle/Ellipse rotate or scale drag currently in progress.
    roto_shape_drag: Option<RotoShapeDrag>,
    /// Mapping from the editable node's image space to the displayed image.
    /// Identity unless the node is edited while a differently-sized comp is
    /// shown in the viewer.
    pub edit_map: EditSpaceMap,
    /// Crop node whose slider edit last armed the transient bounds guide.
    crop_overlay_node: Option<NodeId>,
    /// Time at which that guide disappears. Each parameter change pushes it
    /// forward, so a continuous drag keeps the guide on screen.
    crop_overlay_until: Option<Instant>,
}

impl Default for ViewerState {
    fn default() -> Self {
        ViewerState {
            zoom: 1.0,
            pan: Vec2::ZERO,
            fit: true,
            channel: 0,
            alpha_state: AlphaState::Premultiplied,
            exposure: 0.0,
            gamma: 1.0,
            lut: false,
            checker: true,
            image_rect: Rect::NOTHING,
            canvas_rect: Rect::NOTHING,
            wipe_dragging: false,
            last_size: [0, 0],
            overlay_drag: None,
            mask_selection: None,
            mask_marquee_origin: None,
            mask_marquee: None,
            color_pick_origin: None,
            color_pick_rect: None,
            grid_drag: None,
            grid_selection: None,
            roto_paint: None,
            roto_brush_paint: None,
            transform_focus: None,
            transform_fit_pending: false,
            fit_pin_pending: false,
            transform_drag: None,
            relight_drag: None,
            roto_shape_drag: None,
            edit_map: EditSpaceMap::identity(),
            crop_overlay_node: None,
            crop_overlay_until: None,
        }
    }
}

impl ViewerState {
    /// Track which Transform owns the gizmo. A different Transform gets a
    /// fresh zoom anchor, and losing the gizmo clears any live drag.
    fn focus_transform(&mut self, id: Option<NodeId>) {
        match id {
            Some(id) if self.transform_focus != Some(id) => {
                self.transform_focus = Some(id);
                self.transform_fit_pending = self.fit;
                self.transform_drag = None;
            }
            Some(_) => {}
            None => {
                self.transform_focus = None;
                self.transform_fit_pending = false;
                self.transform_drag = None;
            }
        }
    }

    /// Keep the current Fit scale when an inspector control is edited. Without
    /// this, a parameter change rebuilds the image and Fit recomputes zoom and
    /// pan from scratch, so the view appears to jump back to its old size.
    pub fn pin_fit_from_edit(&mut self) {
        if self.fit {
            self.fit_pin_pending = true;
        }
    }

    /// Arm the Crop guide after an inspector edit. Repeated edits push the
    /// expiry forward, so the guide stays visible for the whole slider drag.
    pub fn arm_crop_overlay(&mut self, id: NodeId) {
        self.arm_crop_overlay_at(id, Instant::now());
    }

    fn arm_crop_overlay_at(&mut self, id: NodeId, now: Instant) {
        self.crop_overlay_node = Some(id);
        self.crop_overlay_until = Some(now + CROP_OVERLAY_HOLD);
    }

    fn crop_overlay_active(&self, id: NodeId, now: Instant) -> bool {
        self.crop_overlay_node == Some(id)
            && self
                .crop_overlay_until
                .is_some_and(|until| until > now)
    }

    pub fn display_params(&self) -> (f32, f32, usize, AlphaState) {
        (
            self.exposure,
            if self.lut { 2.2 } else { self.gamma },
            self.channel,
            self.alpha_state,
        )
    }

    /// Forget an unfinished colour-picker area drag. Called when the picker is
    /// cancelled, applied, or no longer armed.
    pub fn clear_color_pick(&mut self) {
        self.color_pick_origin = None;
        self.color_pick_rect = None;
    }

    pub fn channel_name(&self) -> &'static str {
        match self.channel {
            engine::DISPLAY_CHANNEL_R => "R",
            engine::DISPLAY_CHANNEL_G => "G",
            engine::DISPLAY_CHANNEL_B => "B",
            engine::DISPLAY_CHANNEL_A => "A",
            engine::DISPLAY_CHANNEL_RGB => "RGB",
            _ => "RGBA",
        }
    }
}

/// The part of a view-transform name worth putting in a toolbar.
///
/// Configs prefix every ACES output transform with `ACES 2.0 - `, which is the
/// least informative part: the artist needs to read the transfer and the nit
/// level. Long names are left alone.
fn short_view(view: &str) -> &str {
    view.strip_prefix("ACES 2.0 - ").unwrap_or(view)
}

/// Colour-management menu for the viewer toolbar.
///
/// These values belong to the composition, not to the viewer, so the menu edits
/// the project: reopening the comp on another machine reproduces the picture
/// instead of depending on a local preference. Returns true on any change.
fn colour_menu(ui: &mut egui::Ui, colour: &mut crate::engine::ocio::ColourSettings) -> bool {
    let mut changed = false;
    let label = if colour.ocio {
        format!("View: {}", short_view(&colour.view))
    } else {
        "View: Gamma".to_string()
    };
    ui.menu_button(RichText::new(label).size(theme::scaled(9.5)), |ui| {
        ui.set_min_width(320.0);
        ui.label(
            RichText::new("COLOUR MANAGEMENT")
                .size(theme::scaled(8.5))
                .strong()
                .color(theme::TEXT_FAINT),
        );
        if ui
            .checkbox(&mut colour.ocio, "OpenColorIO display transform")
            .changed()
        {
            changed = true;
        }
        ui.separator();
        let cfg = match colour.config() {
            Ok(cfg) => Some(cfg),
            Err(e) => {
                ui.colored_label(
                    theme::RED,
                    RichText::new(format!("Config unavailable: {e}")).size(theme::scaled(9.0)),
                );
                None
            }
        };
        if let Some(cfg) = cfg {
            ui.add_enabled_ui(colour.ocio, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Working space")
                            .size(theme::scaled(9.0))
                            .color(theme::TEXT_DIM),
                    );
                    egui::ComboBox::from_id_salt("ocio-scene-space")
                        .width(180.0)
                        .selected_text(colour.scene_space.clone())
                        .show_ui(ui, |ui| {
                            for name in cfg.color_space_names() {
                                if ui
                                    .selectable_label(colour.scene_space == name, &name)
                                    .clicked()
                                {
                                    colour.scene_space = name;
                                    changed = true;
                                }
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Display")
                            .size(theme::scaled(9.0))
                            .color(theme::TEXT_DIM),
                    );
                    egui::ComboBox::from_id_salt("ocio-display")
                        .width(180.0)
                        .selected_text(colour.display.clone())
                        .show_ui(ui, |ui| {
                            for name in cfg.display_names() {
                                if ui.selectable_label(colour.display == name, &name).clicked() {
                                    colour.display = name;
                                    changed = true;
                                }
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("View")
                            .size(theme::scaled(9.0))
                            .color(theme::TEXT_DIM),
                    );
                    egui::ComboBox::from_id_salt("ocio-view")
                        .width(180.0)
                        .selected_text(colour.view.clone())
                        .show_ui(ui, |ui| {
                            for name in cfg.view_names(&colour.display) {
                                if ui.selectable_label(colour.view == name, &name).clicked() {
                                    colour.view = name;
                                    changed = true;
                                }
                            }
                        });
                });
            });
            ui.separator();
            ui.label(
                RichText::new(format!("Config: {}", cfg.name))
                    .size(theme::scaled(8.5))
                    .color(theme::TEXT_FAINT),
            );
        }
        if !colour.ocio {
            ui.label(
                RichText::new("Gamma and LUT stay in charge while OCIO is off.")
                    .size(theme::scaled(8.5))
                    .color(theme::TEXT_FAINT),
            );
        }
    });
    if changed {
        // A new display can invalidate the view name; snap it before the next
        // rebuild so the viewer never asks for a chain the config lacks.
        colour.normalise();
    }
    changed
}

/// The format caption reports the logical full-resolution image size, not the
/// proxy texture that happens to be on screen.
fn format_label(dw: usize, dh: usize) -> String {
    format!("{} × {}", dw.max(1), dh.max(1))
}

/// Anchor the caption just outside the image's upper-right corner, but keep
/// it inside the viewer when the image is panned against an edge.
fn format_label_pos(img_rect: Rect, canvas_rect: Rect) -> Pos2 {
    let min_x = canvas_rect.left() + 4.0;
    let max_x = (canvas_rect.right() - 4.0).max(min_x);
    let min_y = canvas_rect.top() + 12.0;
    let max_y = (canvas_rect.bottom() - 4.0).max(min_y);
    Pos2::new(
        img_rect.right().clamp(min_x, max_x),
        (img_rect.top() - 4.0).clamp(min_y, max_y),
    )
}

/// Fit rectangle used by the control-monitor Viewer. It is kept separate from
/// the editing Viewer so a monitor on another screen can never inherit a pan
/// or zoom chosen while inspecting a mask handle.
fn mirror_image_rect(canvas: Rect, full_size: [usize; 2]) -> Rect {
    let width = full_size[0].max(1) as f32;
    let height = full_size[1].max(1) as f32;
    let available = (canvas.size() - Vec2::splat(28.0)).max(Vec2::splat(16.0));
    let zoom = (available.x / width)
        .min(available.y / height)
        .clamp(0.02, 4.0);
    Rect::from_center_size(
        canvas.center(),
        Vec2::new(width * zoom, height * zoom),
    )
}

/// Alpha checkerboard, shared by the editing Viewer and the control monitor so
/// both show transparency identically.
fn paint_checkerboard(painter: &egui::Painter, rect: Rect, img_rect: Rect) {
    let step = 12.0;
    let clip = rect.intersect(img_rect);
    if !clip.is_positive() {
        return;
    }
    let x0 = ((clip.left() - img_rect.left()) / step).floor() as i32;
    let y0 = ((clip.top() - img_rect.top()) / step).floor() as i32;
    let nx = ((clip.width() / step).ceil() as i32 + 1).min(400);
    let ny = ((clip.height() / step).ceil() as i32 + 1).min(400);
    for yy in 0..ny {
        for xx in 0..nx {
            let gx = x0 + xx;
            let gy = y0 + yy;
            let color = if (gx + gy) % 2 == 0 {
                Color32::from_rgb(58, 58, 58)
            } else {
                Color32::from_rgb(44, 44, 44)
            };
            let cell = Rect::from_min_size(
                img_rect.min + Vec2::new(gx as f32 * step, gy as f32 * step),
                Vec2::splat(step),
            )
            .intersect(clip);
            if cell.is_positive() {
                painter.rect_filled(cell, 0.0, color);
            }
        }
    }
}

/// Make the overlay show the mask as it evaluates at the current frame, so
/// dragging a point at frame 40 edits what the renderer actually draws there.
fn sync_mask_to_frame(node: &mut Node, frame: i32) {
    if let Some(p) = node.param_mut("points") {
        if p.is_animated() {
            p.value = p.value_at(frame as f32);
        }
    }
}

fn sync_roto_items_to_frame(node: &mut Node, frame: i32) {
    if let Some(p) = node.param_mut(engine::roto::SHAPES_PARAM) {
        if p.is_animated() {
            p.value = p.value_at(frame as f32);
        }
    }
}

/// Persist a viewer edit. With auto-key on (or once the mask already has keys)
/// the edit becomes a key at the current frame; otherwise it changes the
/// static point list.
fn commit_mask_points(node: &mut Node, frame: i32, auto_key: bool) {
    let Some(p) = node.param_mut("points") else { return };
    if !p.is_animated() && !auto_key {
        return;
    }
    let value = p.value.clone();
    let interp = p.key_interp_at(frame as f32);
    p.set_key(frame as f32, value, interp);
}

/// Legacy helper kept for project-expression regressions. The GridWarp preset
/// menu no longer exposes Wiggle; Wobble now lives in the Deform node.
#[allow(dead_code)]
fn apply_grid_wiggle(node: &mut Node, amount: f32) -> bool {
    let language = node
        .param("points")
        .map(|param| param.expression_language)
        .unwrap_or(ExpressionLanguage::Native);
    crate::model::node::set_grid_wiggle(node, language, amount)
}

fn clear_grid_expression(node: &mut Node) -> bool {
    let Some(param) = node.param_mut("points") else {
        return false;
    };
    if param.expression.is_none() {
        return false;
    }
    param.expression = None;
    true
}

/// Explicit key action for GridWarp. Unlike drag AutoKey this always creates a
/// key at the current frame, which is how an artist starts a new mesh move.
fn key_grid_points(node: &mut Node, frame: i32) -> bool {
    let Some(param) = node.param_mut("points") else {
        return false;
    };
    let value = param.value.clone();
    let interp = param.key_interp_at(frame as f32);
    param.set_key(frame as f32, value, interp);
    true
}

/// Every spline overlay drag belongs to an on-curve point, including tangents
/// and the feather tip. Selecting any of them selects the green point.
fn mask_drag_index(drag: OverlayDrag) -> Option<usize> {
    match drag {
        OverlayDrag::Point(i)
        | OverlayDrag::InHandle(i)
        | OverlayDrag::OutHandle(i)
        | OverlayDrag::Feather(i) => Some(i),
        _ => None,
    }
}

fn normalised_point(p: Pos2, img_rect: Rect, map: &EditSpaceMap) -> [f32; 2] {
    map.to_node([
        (p.x - img_rect.left()) / img_rect.width().max(1.0),
        (p.y - img_rect.top()) / img_rect.height().max(1.0),
    ])
}

/// Draw authored paint samples in viewer space. The spline overlay still draws
/// vector Roto items; paint strokes need their own path so brush, clone and
/// reveal layers stay visible while the tool is active.
fn paint_roto_strokes(painter: &egui::Painter, node: Option<&Node>, img_rect: Rect, zoom: f32) {
    let Some(node) = node else { return };
    if node.kind != NodeKind::Roto {
        return;
    }
    for item in engine::roto::decode(node) {
        if item.stroke.is_empty() {
            continue;
        }
        let color = if item.item_type == engine::roto::ITEM_ERASER {
            Color32::from_rgba_unmultiplied(240, 110, 110, 220)
        } else if item.item_type == engine::roto::ITEM_REVEAL_ERASER {
            Color32::from_rgba_unmultiplied(160, 185, 255, 220)
        } else if item.item_type == engine::roto::ITEM_CLONE {
            Color32::from_rgba_unmultiplied(110, 220, 150, 220)
        } else if item.item_type == engine::roto::ITEM_REVEAL {
            Color32::from_rgba_unmultiplied(120, 170, 250, 220)
        } else {
            let c = item.color;
            Color32::from_rgba_unmultiplied(
                (c[0].clamp(0.0, 1.0) * 255.0) as u8,
                (c[1].clamp(0.0, 1.0) * 255.0) as u8,
                (c[2].clamp(0.0, 1.0) * 255.0) as u8,
                220,
            )
        };
        let stroke = Stroke::new(1.2_f32, color);
        let mut previous = None;
        for sample in &item.stroke {
            let p = egui::pos2(
                img_rect.left() + sample.pos[0] * img_rect.width(),
                img_rect.top() + sample.pos[1] * img_rect.height(),
            );
            if let Some(prev) = previous {
                painter.line_segment([prev, p], stroke);
            }
            let radius = (sample.size * zoom * 0.5).max(1.0);
            painter.circle_stroke(p, radius, stroke);
            previous = Some(p);
        }
    }
}

/// Foreground/background constraint stamps for WizaM. Green marks pixels
/// the segmentation must keep; red marks pixels it must reject.
fn paint_roto_brush_strokes(painter: &egui::Painter, node: Option<&Node>, img_rect: Rect, zoom: f32) {
    let Some(node) = node else { return };
    if node.kind != NodeKind::RotoBrush {
        return;
    }
    let stamps = engine::roto_brush::decode(node);
    if stamps.is_empty() {
        return;
    }
    let mut previous: Option<(Pos2, u8)> = None;
    for stamp in stamps {
        let p = egui::pos2(
            img_rect.left() + stamp.pos[0] * img_rect.width(),
            img_rect.top() + stamp.pos[1] * img_rect.height(),
        );
        let color = if stamp.label == engine::roto_brush::LABEL_BACKGROUND {
            Color32::from_rgba_unmultiplied(244, 96, 96, 220)
        } else {
            Color32::from_rgba_unmultiplied(92, 226, 140, 220)
        };
        let stroke = Stroke::new(1.2_f32, color);
        if let Some((prev, label)) = previous {
            if label == stamp.label {
                painter.line_segment([prev, p], stroke);
            }
        }
        painter.circle_stroke(p, (stamp.radius * zoom).max(2.0), stroke);
        previous = Some((p, stamp.label));
    }
}

/// `C` collapses both handles; `Z` returns them to their idle automatic
/// positions. Both clear stored offsets so the result is predictable even
/// after freehand handle edits. One call edits the whole selection.
fn set_mask_points_smooth(node: &mut Node, indices: &[usize], smooth: bool) -> bool {
    let mut points = node.points("points");
    let mut changed = false;
    for &index in indices {
        let Some(point) = points.get_mut(index) else {
            continue;
        };
        let already_idle = point.smooth == smooth
            && point.in_handle == [0.0, 0.0]
            && point.out_handle == [0.0, 0.0];
        if already_idle {
            continue;
        }
        if smooth {
            point.make_smooth();
        } else {
            point.make_corner();
        }
        changed = true;
    }
    if changed {
        node.set_points("points", points);
    }
    changed
}

/// Apply the Roto Edge Snap knob while painting. The search radius is a
/// quarter of the brush size (clamped), so a fine brush stays local. Strength
/// blends pointer and edge; 0 leaves the old freehand behaviour untouched.
fn snapped_paint_position(node: &Node, image: Option<&Image>, pos: [f32; 2]) -> [f32; 2] {
    let amount = node.f("edge_snap").clamp(0.0, 1.0);
    if amount <= 0.0 {
        return pos;
    }
    let Some(img) = image else {
        return pos;
    };
    let radius = ((node.f("brush_size").max(1.0) * 0.25).round() as usize).clamp(2, 24);
    match engine::roto::snap_paint_position(img, pos, radius) {
        Some(edge) => [
            pos[0] + (edge[0] - pos[0]) * amount,
            pos[1] + (edge[1] - pos[1]) * amount,
        ],
        None => pos,
    }
}

/// A plain primary drag on Roto's empty image space is a rubber-band select.
/// Shift+drag remains the universal shortcut, but with the Select tool active
/// Roto artists should not have to hold a modifier to box their spline points.
/// Dragging a point/handle/feather still belongs to that point, and paint
/// tools keep the whole canvas for brush strokes.
fn roto_plain_drag_selects(
    node: &Node,
    origin: Pos2,
    img_rect: Rect,
    hit: Option<OverlayDrag>,
) -> bool {
    node.kind == NodeKind::Roto
        && node.e("paint_tool") == 0
        && !engine::roto::active_is_locked(node)
        && engine::roto::active_item_type(node) == engine::roto::ITEM_SHAPE
        && !node.points("points").is_empty()
        && hit.is_none()
        && img_rect.contains(origin)
}

/// An open Roto spline closes when the pointer returns to its first point.
/// The regular handle hit test supplies the same generous grab radius used
/// for selecting points, so closing does not require pixel-perfect aiming.
fn roto_close_click(node: &Node, p: Pos2, img_rect: Rect, _zoom: f32, map: &EditSpaceMap) -> bool {
    if node.kind != NodeKind::Roto
        || !matches!(node.e("paint_tool"), 0 | engine::roto::ITEM_CLONE)
        || engine::roto::active_is_locked(node)
        || !engine::roto::active_is_open(node)
    {
        return false;
    }
    let points = roto_overlay_points(node, roto_aspect(img_rect));
    if points.len() < 3 {
        return false;
    }
    // Test the first on-curve point directly. The generic handle hit test can
    // return a coincident Bezier handle instead, which should not prevent the
    // artist from closing the spline on the first point.
    p.distance(screen_pos(points[0].pos, img_rect, map)) <= MASK_POINT_HIT
}

/// Shift-click toggles one point in the current selection. Keeping the node
/// id in the state prevents a point index from leaking across masks.
fn toggle_mask_point_selection(st: &mut ViewerState, node_id: NodeId, index: usize) {
    match st.mask_selection.as_mut() {
        Some((id, indices)) if *id == node_id => {
            if let Some(at) = indices.iter().position(|&i| i == index) {
                indices.remove(at);
            } else {
                indices.push(index);
                indices.sort_unstable();
            }
            if indices.is_empty() {
                st.mask_selection = None;
            }
        }
        _ => st.mask_selection = Some((node_id, vec![index])),
    }
}

/// Collect every on-curve point whose green dot falls inside a rubber band.
/// Hidden corner points of Rect/Ellipse are ignored.
fn select_mask_points_in_rect(
    node: &Node,
    band: Rect,
    img_rect: Rect,
    map: &EditSpaceMap,
) -> Vec<usize> {
    let points = roto_overlay_points(node, roto_aspect(img_rect));
    mask_indices(node.e("shape"), points.len())
        .into_iter()
        .filter(|&i| band.contains(screen_pos(points[i].pos, img_rect, map)))
        .collect()
}

/// Pattern and search sizes are two channel pixel dimensions.
fn set_size_param(node: &mut Node, key: &str, value: [f32; 2]) -> bool {
    if let Some(p) = node.param_mut(key) {
        if p.value == Value::Vec2(value) {
            return false;
        }
        p.expression = None;
        p.expression_language = crate::model::ExpressionLanguage::Native;
        p.value = Value::Vec2(value);
        true
    } else {
        false
    }
}

/// Compact width × height control used in the tracker's viewer toolbar.
fn size_control(
    ui: &mut egui::Ui,
    node: &mut Node,
    key: &str,
    label: &str,
    min: i32,
    changed: &mut bool,
) {
    ui.label(RichText::new(label).size(theme::scaled(9.0)).color(theme::TEXT_DIM));
    let mut size = node.v2(key);
    for axis in 0..2 {
        let mut value = size[axis] as i32;
        if ui
            .add_sized(
                [40.0, 18.0],
                egui::DragValue::new(&mut value).speed(1.0).range(min..=2000),
            )
            .changed()
        {
            size[axis] = value as f32;
            *changed |= set_size_param(node, key, size);
        }
        if axis == 0 {
            ui.label("×");
        }
    }
}

/// Tracker keys are dense one-per-frame samples, so they always interpolate
/// linearly rather than inheriting the mask spline's default smooth easing.
fn commit_track_points(node: &mut Node, frame: i32, auto_key: bool) {
    let Some(p) = node.param_mut("points") else { return };
    if !p.is_animated() && !auto_key {
        return;
    }
    let value = p.value.clone();
    p.set_key(frame as f32, value, Interp::Linear);
}

/// Which image the viewer is showing relative to the selected tracker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackerView {
    /// The displayed image is unrelated to this tracker, so its overlay would
    /// be a lie: it is not drawn at all.
    Hidden,
    /// The viewer shows the tracker's input, which is the space the keyed
    /// points live in.
    Input,
    /// The viewer shows the tracker's output, which the node may have warped.
    Output,
}

/// Draw a small vector brush/eraser at the pointer. egui 0.29 has no custom
/// CursorIcon, so the native cursor is hidden and this overlay stands in for
/// it while the pointer is over the viewer canvas.
fn paint_roto_tool_cursor(painter: &egui::Painter, tool: usize, p: Pos2) {
    let origin = p - Vec2::new(7.0, 6.0);
    let at = |x: f32, y: f32| origin + Vec2::new(x, y);
    let outline = Stroke::new(1.5_f32, Color32::from_rgb(24, 24, 28));
    match tool {
        engine::roto::ITEM_BRUSH => {
            painter.add(egui::Shape::convex_polygon(
                vec![at(1.0, 17.0), at(4.0, 20.0), at(16.0, 8.0), at(13.0, 5.0)],
                Color32::from_rgb(176, 110, 58),
                outline,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![at(12.0, 4.0), at(17.0, 9.0), at(14.0, 12.0), at(9.0, 7.0)],
                Color32::from_rgb(206, 210, 216),
                outline,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![at(14.0, 11.0), at(19.0, 6.0), at(24.0, 13.0), at(19.0, 18.0), at(16.0, 15.0)],
                Color32::from_rgb(48, 40, 36),
                outline,
            ));
        }
        engine::roto::ITEM_ERASER => {
            painter.add(egui::Shape::convex_polygon(
                vec![at(3.0, 15.0), at(14.0, 4.0), at(23.0, 13.0), at(12.0, 24.0)],
                Color32::from_rgb(238, 126, 154),
                outline,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![at(8.0, 20.0), at(17.0, 11.0), at(20.0, 14.0), at(11.0, 23.0)],
                Color32::from_rgb(250, 244, 248),
                outline,
            ));
        }
        engine::roto::ITEM_REVEAL_ERASER => {
            painter.add(egui::Shape::convex_polygon(
                vec![at(3.0, 15.0), at(14.0, 4.0), at(23.0, 13.0), at(12.0, 24.0)],
                Color32::from_rgb(150, 180, 252),
                outline,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![at(8.0, 20.0), at(17.0, 11.0), at(20.0, 14.0), at(11.0, 23.0)],
                Color32::from_rgb(244, 248, 255),
                outline,
            ));
        }
        _ => {}
    }
}

/// A Fusion-style progress card over the plate while a long computation runs.
/// The stage name makes it obvious that Noda is computing, not hung. Shared by
/// the 3D Camera solve and the incremental ContactSheet build.
fn paint_compute_progress(
    painter: &egui::Painter,
    img_rect: Rect,
    title: &str,
    stage: &str,
    done: usize,
    total: usize,
) {
    if !img_rect.is_positive() {
        return;
    }
    let width = img_rect.width().min(300.0).max(170.0);
    let rect = Rect::from_center_size(img_rect.center(), Vec2::new(width, 50.0));
    painter.rect_filled(rect, 5.0, Color32::from_rgba_unmultiplied(24, 38, 44, 226));
    painter.rect_stroke(
        rect,
        5.0,
        Stroke::new(1.0_f32, Color32::from_rgb(90, 205, 225)),
    );
    painter.text(
        rect.center_top() + Vec2::new(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        title,
        egui::FontId::proportional(theme::scaled(11.0)),
        Color32::from_rgb(232, 244, 246),
    );
    let bar = Rect::from_min_size(
        rect.left_center() + Vec2::new(12.0, -1.0),
        Vec2::new(width - 24.0, 7.0),
    );
    painter.rect_filled(bar, 3.0, Color32::from_rgb(12, 24, 28));
    let fraction = if total > 0 {
        (done as f32 / total as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    if fraction > 0.0 {
        painter.rect_filled(
            Rect::from_min_size(bar.min, Vec2::new(bar.width() * fraction, bar.height())),
            3.0,
            Color32::from_rgb(80, 210, 190),
        );
    }
    painter.text(
        rect.center_bottom() + Vec2::new(0.0, -12.0),
        egui::Align2::CENTER_CENTER,
        format!("{stage} · {done}/{total}"),
        egui::FontId::proportional(theme::scaled(9.0)),
        Color32::from_rgb(178, 208, 214),
    );
}

/// Draw the last camera solve's reprojection residuals on the current frame.
/// Green dots are inliers, red dots are rejected observations; the line joins
/// the measured tracker position to where the solved camera would project it.
fn paint_camera_solve_overlay(
    painter: &egui::Painter,
    overlay: &[crate::engine::tracking3d_solve::SolveOverlayEntry],
    img_rect: Rect,
    frame: i32,
) {
    for entry in overlay.iter().filter(|entry| entry.frame == frame) {
        if !entry.x.is_finite() || !entry.y.is_finite() {
            continue;
        }
        let observed = egui::pos2(
            img_rect.left() + entry.x * img_rect.width(),
            img_rect.top() + entry.y * img_rect.height(),
        );
        let colour = if entry.inlier {
            Color32::from_rgb(92, 226, 140)
        } else {
            Color32::from_rgb(244, 92, 92)
        };
        let stroke = Stroke::new(1.1_f32, colour);
        if entry.px.is_finite() && entry.py.is_finite() {
            let predicted = egui::pos2(
                img_rect.left() + entry.px * img_rect.width(),
                img_rect.top() + entry.py * img_rect.height(),
            );
            painter.line_segment([observed, predicted], stroke);
            painter.circle_stroke(predicted, 2.5_f32, stroke);
        }
        painter.circle_stroke(observed, 4.0_f32, stroke);
    }
}

/// Read-only picture for a second native window, typically placed on a
/// control monitor. It deliberately has no toolbars or hit testing: the artist
/// keeps editing in the main Viewer while this window simply follows the same
/// render, frame, channel and display transform.
pub fn show_mirror(
    ui: &mut egui::Ui,
    st: &mut ViewerState,
    tex: Option<&egui::TextureHandle>,
    gpu: Option<(GpuFrame, &GpuPreview)>,
    full_size: [usize; 2],
    node_name: &str,
    frame: i32,
    display: (f32, f32, usize, AlphaState),
    checker: bool,
) {
    let [dw, dh] = if full_size[0] > 0 && full_size[1] > 0 {
        full_size
    } else {
        [1, 1]
    };
    st.exposure = display.0;
    st.gamma = display.1;
    st.lut = false;
    st.channel = display.2;
    st.alpha_state = display.3;
    st.checker = checker;
    st.fit = true;
    st.pan = Vec2::ZERO;

    let header = format!(
        "Viewer — control monitor:  {}@{}   {}   {}x{}   read-only",
        node_name,
        frame,
        st.channel_name(),
        dw,
        dh
    );
    theme::strip(ui, &header);

    let rect = ui.available_rect_before_wrap();
    st.canvas_rect = rect;
    if rect.width() < 10.0 || rect.height() < 10.0 {
        return;
    }
    let img_rect = mirror_image_rect(rect, [dw, dh]);
    st.zoom = img_rect.width() / dw as f32;
    st.image_rect = img_rect;

    let _response = ui.allocate_rect(rect, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::BG_VIEWER);
    if checker && (tex.is_some() || gpu.is_some()) {
        paint_checkerboard(&painter, rect, img_rect);
    }

    if let Some((gpu_frame, backend)) = gpu {
        if let Some(callback) = backend.paint_callback(
            gpu_frame,
            img_rect,
            display.0,
            display.1,
            display.2,
            display.3,
        ) {
            painter.add(callback);
        } else if let Some(texture) = tex {
            painter.image(
                texture.id(),
                img_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        painter.rect_stroke(
            img_rect,
            0.0,
            Stroke::new(1.0_f32, Color32::from_rgb(80, 80, 80)),
        );
    } else if let Some(texture) = tex {
        painter.image(
            texture.id(),
            img_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        painter.rect_stroke(
            img_rect,
            0.0,
            Stroke::new(1.0_f32, Color32::from_rgb(80, 80, 80)),
        );
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "No image to mirror",
            egui::FontId::proportional(theme::scaled(12.0)),
            theme::TEXT_FAINT,
        );
    }

    if (tex.is_some() || gpu.is_some()) && img_rect.is_positive() {
        painter.text(
            format_label_pos(img_rect, rect),
            egui::Align2::RIGHT_BOTTOM,
            format_label(dw, dh),
            egui::FontId::proportional(theme::scaled(10.0)),
            theme::TEXT_DIM,
        );
    }
}

/// Read-only picture for an extra pane of the 1/2/4 Viewer layout. Display
/// settings and the frame come from the editing Viewer; zoom, pan and Fit are
/// local to the pane so comparing two nodes never fights over framing.
pub fn show_pane(
    ui: &mut egui::Ui,
    st: &mut ViewerState,
    tex: Option<&egui::TextureHandle>,
    full_size: [usize; 2],
    node_name: &str,
    frame: i32,
    display: (f32, f32, usize, AlphaState),
    checker: bool,
) {
    st.exposure = display.0;
    st.gamma = display.1;
    st.lut = false;
    st.channel = display.2;
    st.alpha_state = display.3;
    st.checker = checker;

    let [dw, dh] = if full_size[0] > 0 && full_size[1] > 0 {
        full_size
    } else {
        [1, 1]
    };
    if [dw, dh] != st.last_size {
        // Keep a hand-picked zoom in the same visual scale when the logical
        // frame size changes (proxy/full swap, different source resolution).
        if !st.fit && st.last_size[0] > 0 && st.last_size[1] > 0 {
            let sx = st.last_size[0] as f32 / dw as f32;
            let sy = st.last_size[1] as f32 / dh as f32;
            st.zoom *= (sx + sy) * 0.5;
        }
        st.last_size = [dw, dh];
    }

    let header = format!(
        "Viewer:  {}@{}   {}   {}x{}   {:.0}%",
        node_name,
        frame,
        st.channel_name(),
        dw,
        dh,
        st.zoom * 100.0
    );
    theme::strip(ui, &header);

    let rect = ui.available_rect_before_wrap();
    st.canvas_rect = rect;
    if rect.width() < 10.0 || rect.height() < 10.0 {
        return;
    }
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::BG_VIEWER);

    let (w, h) = (dw.max(1) as f32, dh.max(1) as f32);
    if st.fit {
        let avail = (rect.size() - Vec2::new(20.0, 20.0)).max(Vec2::splat(16.0));
        st.zoom = (avail.x / w).min(avail.y / h).clamp(0.02, 8.0);
        st.pan = Vec2::ZERO;
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll.abs() > 0.0 {
            let old = st.zoom;
            let new = (st.zoom * (1.0 + scroll * 0.0015)).clamp(0.02, 8.0);
            if let Some(p) = ui.input(|i| i.pointer.hover_pos()) {
                let center = rect.center() + st.pan;
                let world = (p - center) / old;
                st.pan = p - rect.center() - world * new;
            }
            st.zoom = new;
            st.fit = false;
        }
    }
    if resp.dragged() {
        st.pan += resp.drag_delta();
        st.fit = false;
    }
    if resp.double_clicked() {
        st.fit = true;
    }
    let img_rect = Rect::from_center_size(rect.center() + st.pan, Vec2::new(w * st.zoom, h * st.zoom));
    st.image_rect = img_rect;

    if checker && tex.is_some() {
        paint_checkerboard(&painter, rect, img_rect);
    }
    if let Some(texture) = tex {
        painter.image(
            texture.id(),
            img_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        painter.rect_stroke(
            img_rect,
            0.0,
            Stroke::new(1.0_f32, Color32::from_rgb(80, 80, 80)),
        );
        painter.text(
            format_label_pos(img_rect, rect),
            egui::Align2::RIGHT_BOTTOM,
            format_label(dw, dh),
            egui::FontId::proportional(theme::scaled(10.0)),
            theme::TEXT_DIM,
        );
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "No image",
            egui::FontId::proportional(theme::scaled(12.0)),
            theme::TEXT_FAINT,
        );
    }
}

pub fn show(
    ui: &mut egui::Ui,
    st: &mut ViewerState,
    colour: &mut crate::engine::ocio::ColourSettings,
    tex: Option<&egui::TextureHandle>,
    gpu: Option<(GpuFrame, &GpuPreview)>,
    image: Option<&Image>,
    full_size: [usize; 2],
    node_name: &str,
    frame: i32,
    auto_key: &mut bool,
    track_progress: Option<(usize, usize)>,
    camera_solve_progress: Option<&(String, usize, usize)>,
    contact_sheet_progress: Option<&(String, usize, usize)>,
    render_progress: Option<&(String, usize, usize)>,
    actions: &mut Vec<Action>,
    hover: &mut Option<(usize, usize, [f32; 4])>,
    mut mask: Option<&mut Node>,
    mut grid: Option<&mut Node>,
    grid_display: Option<&Node>,
    mut ramp: Option<&mut Node>,
    mut tracker: Option<&mut Node>,
    mut transform: Option<&mut Node>,
    mut relight: Option<&mut Node>,
    mut corner_pin: Option<&mut Node>,
    crop: Option<&Node>,
    transform_values: Option<TransformGizmoValues>,
    relight_values: Option<RelightGizmoValues>,
    corner_pin_values: Option<CornerPinGizmoValues>,
    tracker_view: TrackerView,
    camera_solve: &[crate::engine::tracking3d_solve::SolveOverlayEntry],
    block_pan: bool,
    picker: Option<&ColorPickerTarget>,
    crypto_picker: Option<NodeId>,
    layout: &mut crate::ui::viewport3d::ViewLayout,
) -> bool {
    let mut changed = false;
    st.alpha_state = image.map_or(AlphaState::Premultiplied, |img| img.alpha_state);
    let transform_id = transform.as_ref().map(|n| n.id);
    let transform_active = transform_id.is_some();
    let relight_id = relight.as_ref().map(|n| n.id);
    let relight_values = relight_values
        .or_else(|| relight.as_ref().map(|node| RelightGizmoValues::from_node(&**node)));
    let corner_pin_values = corner_pin_values
        .or_else(|| corner_pin.as_deref().map(CornerPinGizmoValues::from_node));
    if st.relight_drag.is_some_and(|id| Some(id) != relight_id) {
        st.relight_drag = None;
    }
    // The gizmo belongs to the selected Transform, which may not be the node
    // currently displayed. Label it so the handles are never ambiguous.
    let transform_label = transform.as_ref().map(|n| n.name.clone());
    st.focus_transform(transform_id);
    // An armed eyedropper owns the left button: it must not pan, add mask
    // points or drag overlays while the user is aiming at a pixel or region.
    let block_pan = block_pan || picker.is_some() || crypto_picker.is_some();
    if picker.is_some() || crypto_picker.is_some() {
        // Arming the eyedropper transfers the left button to sampling. Drop any
        // overlay drag left over from the previous frame so it cannot continue
        // underneath the picker.
        st.roto_paint = None;
        st.roto_brush_paint = None;
        st.transform_drag = None;
        st.relight_drag = None;
        st.grid_drag = None;
        st.overlay_drag = None;
        st.mask_marquee_origin = None;
        st.mask_marquee = None;
    } else {
        st.clear_color_pick();
    }
    if tracker_view == TrackerView::Hidden {
        tracker = None;
    }
    if let Some(node) = mask.as_deref_mut() {
        sync_mask_to_frame(node, frame);
        if node.kind == NodeKind::Roto {
            sync_roto_items_to_frame(node, frame);
        }
    }
    if let Some(node) = tracker.as_deref_mut() {
        sync_mask_to_frame(node, frame);
    }
    if let Some(node) = grid.as_deref_mut() {
        sync_mask_to_frame(node, frame);
    }
    if st.grid_selection.is_some_and(|(id, _)| grid.as_deref().map(|n| n.id) != Some(id)) {
        st.grid_selection = None;
        st.grid_drag = None;
    }
    let roto_paint_active = mask.as_deref().is_some_and(|node| {
        node.kind == NodeKind::Roto
            && node.e("paint_tool") > 0
            && node.e("paint_tool") != engine::roto::ITEM_CLONE
            && !engine::roto::active_is_locked(node)
    });
    if st.roto_paint.is_some_and(|(id, _)| {
        !roto_paint_active || mask.as_deref().map(|n| n.id) != Some(id)
    }) {
        st.roto_paint = None;
    }
    let roto_brush_active = mask
        .as_deref()
        .is_some_and(|node| node.kind == NodeKind::RotoBrush);
    if st.roto_brush_paint.is_some_and(|(id, _)| {
        !roto_brush_active || mask.as_deref().map(|n| n.id) != Some(id)
    }) {
        st.roto_brush_paint = None;
    }
    let mut clear_selection = false;
    if let Some((id, indices)) = st.mask_selection.as_mut() {
        let point_count = mask
            .as_deref()
            .filter(|node| node.id == *id)
            .map(|node| node.points("points").len());
        match point_count {
            Some(count) => indices.retain(|index| *index < count),
            None => clear_selection = true,
        }
        if indices.is_empty() {
            clear_selection = true;
        }
    }
    if clear_selection {
        st.mask_selection = None;
    }
    let (iw, ih) = image.map(|i| (i.w, i.h)).unwrap_or((0, 0));
    // `full_size` is the logical image size, independent of the resolution of
    // the texture currently on screen. Using it for layout means switching
    // between a proxy preview and a full render cannot resize the viewer.
    let [dw, dh] = if full_size[0] > 0 && full_size[1] > 0 {
        full_size
    } else {
        [iw, ih]
    };
    if dw > 0 && dh > 0 && [dw, dh] != st.last_size {
        // While a Transform gizmo is on screen the viewer scale belongs to
        // the user. A proxy/full swap or a source format change must not
        // quietly undo the zoom they chose to inspect the transform.
        if !st.fit && !transform_active && st.last_size[0] > 0 && st.last_size[1] > 0 {
            let sx = st.last_size[0] as f32 / dw as f32;
            let sy = st.last_size[1] as f32 / dh as f32;
            st.zoom *= (sx + sy) * 0.5;
        }
        st.last_size = [dw, dh];
    }
    let header = format!(
        "Viewer1:  1:{:.2}   {}@{}   {}   {}x{}",
        st.zoom,
        node_name,
        frame,
        st.channel_name(),
        dw,
        dh
    );
    theme::strip(ui, &header);

    // When the tracker is the node on screen the viewer shows its output, so
    // the overlay has to be drawn in that same warped space. Otherwise the
    // boxes stay behind while the plate moves under them.
    let overlay_map: Option<engine::TrackPointMap> = match tracker_view {
        TrackerView::Output => tracker
            .as_deref()
            .and_then(|n| engine::tracker_output_map(n, frame as f32, [dw, dh])),
        _ => None,
    };
    let overlay_map = overlay_map.as_ref();

    // ---- toolbar -------------------------------------------------------
    // With OpenColorIO on, the display transform owns the encoding, so the
    // gamma and LUT controls would silently do nothing. They are disabled
    // rather than left to mislead.
    let ocio_on = colour.ocio;
    // Wrap instead of pushing: in a 2/4 pane layout the toolbar can be wider
    // than its own pane, and a plain horizontal row would shove the sibling
    // pane off to the right.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let a_on = st.channel == engine::DISPLAY_CHANNEL_A;
        if ui.selectable_label(a_on, "A").on_hover_text("Show alpha").clicked() {
            st.channel = if a_on {
                engine::DISPLAY_CHANNEL_RGBA
            } else {
                engine::DISPLAY_CHANNEL_A
            };
        }
        ui.add_enabled_ui(!ocio_on, |ui| {
            if ui
                .selectable_label(st.lut, "LUT")
                .on_hover_text(if ocio_on {
                    "The view transform encodes the image while OCIO is on"
                } else {
                    "Viewer look-up table"
                })
                .clicked()
            {
                st.lut = !st.lut;
            }
            ui.label(
                egui::RichText::new(if st.lut { "on" } else { "off" })
                    .size(theme::scaled(9.5))
                    .color(theme::TEXT_FAINT),
            );
        });
        ui.separator();
        if ui.small_button("Fit").clicked() {
            st.fit = true;
        }
        if ui.small_button("1:1").clicked() {
            st.zoom = 1.0;
            st.pan = Vec2::ZERO;
            st.fit = false;
        }
        ui.separator();
        if ui
            .add(
                egui::Button::new(
                    egui::RichText::new("Exp")
                        .size(theme::scaled(10.0))
                        .color(theme::TEXT_DIM),
                )
                .frame(false),
            )
            .on_hover_text("Exposure — click to reset to 0 EV")
            .clicked()
        {
            st.exposure = 0.0;
        }
        ui.add(
            egui::DragValue::new(&mut st.exposure)
                .speed(0.01)
                .range(-5.0..=5.0)
                .min_decimals(4)
                .max_decimals(4),
        );
        ui.add_enabled_ui(!ocio_on, |ui| {
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new("Y")
                            .size(theme::scaled(10.0))
                            .color(theme::TEXT_DIM),
                    )
                    .frame(false),
                )
                .on_hover_text(if ocio_on {
                    "Encoding comes from the OCIO view transform"
                } else {
                    "Gamma (γ) — click to reset to 1.0"
                })
                .clicked()
            {
                st.gamma = 1.0;
            }
            ui.add(
                egui::DragValue::new(&mut st.gamma)
                    .speed(0.01)
                    .range(0.2..=4.0)
                    .min_decimals(4)
                    .max_decimals(4),
            );
        });
        ui.separator();
        // Colour management is a display-only change: it re-encodes the texture
        // but does not re-evaluate the graph, so it is deliberately not folded
        // into `changed` (which marks the node graph dirty).
        let _ = colour_menu(ui, colour);

        if transform.is_some() {
            ui.separator();
            ui.label(
                RichText::new(
                    "Move centre · Rotate ring · Scale handles · Shift = uniform · Ctrl = fine",
                )
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_DIM),
            );
        }
        if relight.is_some() {
            ui.separator();
            ui.label(
                RichText::new("Relight2D: drag the cyan lamp around the image border")
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_DIM),
            );
        }

        if let Some(node) = mask.as_deref_mut() {
            ui.separator();
            if node.kind == NodeKind::RotoBrush {
                let mode = node.e("brush_mode");
                if ui
                    .selectable_label(mode == 0, "FG")
                    .on_hover_text("Paint definite foreground strokes")
                    .clicked()
                {
                    if let Some(p) = node.param_mut("brush_mode") {
                        p.value = Value::Enum(0);
                    }
                    st.roto_brush_paint = None;
                }
                if ui
                    .selectable_label(mode == 1, "BG")
                    .on_hover_text("Paint definite background strokes")
                    .clicked()
                {
                    if let Some(p) = node.param_mut("brush_mode") {
                        p.value = Value::Enum(1);
                    }
                    st.roto_brush_paint = None;
                }
                let mut size = node.f("brush_size");
                if ui
                    .add(
                        egui::DragValue::new(&mut size)
                            .speed(1.0)
                            .range(1.0..=400.0)
                            .prefix("Size "),
                    )
                    .changed()
                {
                    node.set_f("brush_size", size);
                }
                if ui
                    .small_button("Clear")
                    .on_hover_text("Remove all constraint strokes on this frame")
                    .clicked()
                    && engine::roto_brush::clear_frame(node, frame)
                {
                    changed = true;
                    st.roto_brush_paint = None;
                }
                ui.label(
                    RichText::new("WizaM: paint FG/BG strokes; segmentation updates on release")
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_DIM),
                );
            }
            if node.kind == NodeKind::Roto {
                let tool = node.e("paint_tool");
                let roto_open = engine::roto::active_is_open(node);
                for (i, label) in engine::roto::PAINT_TOOL_OPTIONS.iter().enumerate() {
                    let selected = tool == i
                        || (i == engine::roto::ITEM_REVEAL
                            && tool == engine::roto::ITEM_REVEAL_ERASER);
                    if ui.selectable_label(selected, *label).clicked() {
                        let before = node
                            .param("paint_tool")
                            .map(|p| p.value.clone())
                            .unwrap_or(Value::Enum(0));
                        engine::roto::set_paint_tool(node, i);
                        if let Some(p) = node.param_mut("paint_tool") {
                            p.value = Value::Enum(i);
                            changed |= auto_key_edit(p, frame, *auto_key, &before);
                        }
                        st.roto_paint = None;
                    }
                }
                if tool > 0 {
                    let mut size = node.f("brush_size");
                    if ui
                        .add(
                            egui::DragValue::new(&mut size)
                                .speed(1.0)
                                .range(1.0..=400.0)
                                .prefix("Size "),
                        )
                        .changed()
                    {
                        let before = node.param("brush_size").map(|p| p.value.clone());
                        if let Some(p) = node.param_mut("brush_size") {
                            p.value = Value::Float(size);
                            if let Some(before) = before {
                                changed |= auto_key_edit(p, frame, *auto_key, &before);
                            }
                        }
                    }
                }
                if ui
                    .selectable_label(*auto_key, "AutoKey")
                    .on_hover_text("Key edited Roto items at the current frame")
                    .clicked()
                {
                    *auto_key = !*auto_key;
                }
                ui.label(
                    egui::RichText::new(if tool == 0 {
                        if roto_open {
                            "click add · click the first point to close · drag box selects · Shift+click adds · C/Z"
                        } else {
                            "click add · drag box selects · Shift+click adds · drag selected moves all · C/Z"
                        }
                    } else if tool == engine::roto::ITEM_CLONE {
                        "click add · click the first point to close · Translate samples replacement pixels"
                    } else {
                        "drag on the viewer to paint · Roto item knobs control the brush"
                    })
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_FAINT),
                );
            } else {
                for (i, label) in ["Spline", "Rect", "Ellipse"].iter().enumerate() {
                    if ui.selectable_label(node.e("shape") == i, *label).clicked() {
                        if let Some(p) = node.param_mut("shape") {
                            p.expression = None;
                            p.expression_language = crate::model::ExpressionLanguage::Native;
                            p.value = Value::Enum(i);
                        }
                        changed = true;
                    }
                }
                if ui
                    .selectable_label(*auto_key, "AutoKey")
                    .on_hover_text("Key edited mask points at the current frame")
                    .clicked()
                {
                    *auto_key = !*auto_key;
                }
                ui.label(
                    egui::RichText::new("click add · Shift+drag selects points · C corner · Z smooth · drag green point/yellow handle/red feather · Alt breaks symmetry")
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_FAINT),
                );
            }
        }
        if grid.is_some() {
            ui.separator();
            if ui
                .selectable_label(*auto_key, "AutoKey")
                .on_hover_text("Key edited GridWarp points at the current frame")
                .clicked()
            {
                *auto_key = !*auto_key;
            }
            if ui
                .small_button("Key Grid")
                .on_hover_text("Insert a key for every grid point at this frame (same as K)")
                .clicked()
            {
                if let Some(node) = grid.as_deref_mut() {
                    changed |= key_grid_points(node, frame);
                }
            }
            ui.label(
                egui::RichText::new("GridWarp: drag a red point to reshape · right-click for expressions and wiggle")
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_FAINT),
            );
        }
        if ramp.is_some() {
            ui.separator();
            ui.label(
                egui::RichText::new("Ramp: drag the green start and blue end handles")
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_FAINT),
            );
        }
        if let Some(node) = tracker.as_deref_mut() {
            ui.separator();
            if node.kind == NodeKind::Tracking2D {
                let count = node.points("points").len().max(1);
                let active = (node.i("track").max(0) as usize).min(count - 1) + 1;
                ui.label(
                    egui::RichText::new(format!("track{}", active))
                        .size(theme::scaled(9.5))
                        .color(theme::TEXT),
                );
                if ui.small_button("+").on_hover_text("Add a track at frame centre").clicked() {
                    let mut points = node.points("points");
                    points.push(MaskPoint::new([0.5, 0.5], 0.0));
                    node.set_points("points", points);
                    commit_track_points(node, frame, *auto_key);
                    changed = true;
                }
                if ui.small_button("−").on_hover_text("Remove the last track").clicked() {
                    let mut points = node.points("points");
                    if points.len() > 1 {
                        points.pop();
                        node.set_points("points", points);
                        commit_track_points(node, frame, *auto_key);
                        changed = true;
                    }
                }
                ui.separator();
                size_control(ui, node, "pattern", "Pattern", 3, &mut changed);
                size_control(ui, node, "search", "Search", 5, &mut changed);
                ui.separator();
                if ui.small_button("◀").on_hover_text("Track backwards").clicked() {
                    actions.push(Action::Track(node.id, TrackDirection::Backward));
                }
                if ui.small_button("▶").on_hover_text("Track forwards").clicked() {
                    actions.push(Action::Track(node.id, TrackDirection::Forward));
                }
                if ui.small_button("Clear").on_hover_text("Clear track animation").clicked() {
                    if let Some(p) = node.param_mut("points") {
                        p.clear_keys();
                        changed = true;
                    }
                }
                if let Some((done, total)) = track_progress {
                    ui.label(
                        egui::RichText::new(format!("Tracking {}/{}", done, total))
                            .size(theme::scaled(9.5))
                            .color(theme::ANIM_KEY),
                    );
                    if ui.small_button("Cancel").on_hover_text("Cancel the running analysis").clicked() {
                        actions.push(Action::CancelTrack);
                    }
                }
            } else if node.kind == NodeKind::CameraTracker3D {
                let count = node.points("points").len();
                ui.label(
                    egui::RichText::new(format!("{count} track(s)"))
                        .size(theme::scaled(9.5))
                        .color(theme::TEXT_DIM),
                );
                if ui.small_button("+").on_hover_text("Add a tracker at frame centre").clicked() {
                    let mut points = node.points("points");
                    points.push(MaskPoint::new([0.5, 0.5], 0.0));
                    node.set_points("points", points);
                    commit_track_points(node, frame, *auto_key);
                    changed = true;
                }
                if ui.small_button("−").on_hover_text("Remove the last tracker").clicked() {
                    let mut points = node.points("points");
                    if points.len() > 1 {
                        points.pop();
                        node.set_points("points", points);
                        commit_track_points(node, frame, *auto_key);
                        changed = true;
                    }
                }
                if ui.small_button("Clear").on_hover_text("Clear track animation").clicked() {
                    if let Some(p) = node.param_mut("points") {
                        p.clear_keys();
                        changed = true;
                    }
                }
                if let Some((done, total)) = track_progress {
                    ui.label(
                        egui::RichText::new(format!("Tracking {}/{}", done, total))
                            .size(theme::scaled(9.5))
                            .color(theme::ANIM_KEY),
                    );
                    if ui.small_button("Cancel").on_hover_text("Cancel the running analysis").clicked() {
                        actions.push(Action::CancelTrack);
                    }
                }
                ui.label(
                    egui::RichText::new("click to add · drag a dot to move · green/yellow/red = relevance")
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_FAINT),
                );
            } else {
                ui.label(
                    egui::RichText::new("Corners")
                        .size(theme::scaled(9.5))
                        .color(theme::TEXT_DIM),
                );
            }
            if ui
                .selectable_label(*auto_key, "AutoKey")
                .on_hover_text("Key edited track points at the current frame")
                .clicked()
            {
                *auto_key = !*auto_key;
            }
            ui.label(
                egui::RichText::new(if node.kind == NodeKind::PlanarTracker {
                    "drag the numbered corners to shape the tracked plane"
                } else if node.kind == NodeKind::CameraTracker3D {
                    "click to add a tracker · drag a dot to move it"
                } else {
                    "click to add · drag a point or box handle to size pattern/search · spline follows keyed track positions"
                })
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT),
            );
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt("viewer_channel")
                .width(68.0)
                .selected_text(st.channel_name())
                .show_ui(ui, |ui| {
                    for &(channel, name) in VIEWER_CHANNELS {
                        ui.selectable_value(&mut st.channel, channel, name);
                    }
                });
            if ui
                .selectable_label(st.checker, "◫")
                .on_hover_text("Checkerboard behind alpha")
                .clicked()
            {
                st.checker = !st.checker;
            }
        });
    });

    // ---- canvas --------------------------------------------------------
    let rect = ui.available_rect_before_wrap();
    st.canvas_rect = rect;
    if rect.width() < 10.0 || rect.height() < 10.0 {
        return changed;
    }
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::BG_VIEWER);

    let (w, h) = (dw.max(1) as f32, dh.max(1) as f32);
    if st.fit {
        let avail = (rect.size() - Vec2::new(28.0, 28.0)).max(Vec2::splat(16.0));
        st.zoom = (avail.x / w).min(avail.y / h).clamp(0.02, 4.0);
        st.pan = Vec2::ZERO;
    }
    if st.transform_fit_pending || st.fit_pin_pending {
        // Pin the fit scale reached on this frame. Later parameter edits keep
        // this zoom instead of recomputing Fit after every rebuild.
        st.fit = false;
        st.transform_fit_pending = false;
        st.fit_pin_pending = false;
    }

    if resp.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll.abs() > 0.0 {
            let old = st.zoom;
            let new = (st.zoom * (1.0 + scroll * 0.0015)).clamp(0.02, 8.0);
            if let Some(p) = ui.input(|i| i.pointer.hover_pos()) {
                let center = rect.center() + st.pan;
                let world = (p - center) / old;
                st.pan = p - rect.center() - world * new;
            }
            st.zoom = new;
            st.fit = false;
        }
    }
    // Magnified search view, pinned to the upper-left of the canvas. It reads
    // the same texture as the main image, so the crop is always the frame the
    // viewer is showing, including while scrubbing a shot.
    let zoom = if rect.width() > 80.0 && rect.height() > 80.0 && tex.is_some() {
        tracker
            .as_deref()
            .and_then(|n| tracker_zoom_crop(n, overlay_map, [dw, dh]))
    } else {
        None
    };
    // Match the reference tracker's inset: a wide, short panel at the top left,
    // proportioned to the search window it magnifies.
    let zoom_inset = zoom.map(|(_, _, search, _)| {
        let width = (rect.width() * 0.25)
            .clamp(150.0, 210.0)
            .min(rect.width() - 16.0)
            .max(0.0);
        let height = (16.0 + width * search[1].max(1.0) / search[0].max(1.0))
            .clamp(96.0, 180.0)
            .min(rect.height() - 16.0)
            .max(0.0);
        Rect::from_min_size(rect.min + Vec2::new(8.0, 8.0), Vec2::new(width, height))
    });
    // Clicks and drags on the inset must not edit the track underneath it.
    let over_zoom = |p: Pos2| zoom_inset.map_or(false, |r| r.contains(p));

    let tentative_rect = Rect::from_center_size(
        rect.center() + st.pan,
        Vec2::new(w * st.zoom, h * st.zoom),
    );
    let transform_pixels = transform_pixel_scale(st.zoom);
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let roto_cursor_tool = if picker.is_none() && resp.hovered() {
        mask.as_deref()
            .filter(|node| node.kind == NodeKind::Roto)
            .map(|node| node.e("paint_tool"))
            .filter(|tool| {
                matches!(
                    *tool,
                    engine::roto::ITEM_BRUSH
                        | engine::roto::ITEM_ERASER
                        | engine::roto::ITEM_REVEAL_ERASER
                )
            })
    } else {
        None
    };
    if picker.is_some() || crypto_picker.is_some() {
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
    } else if roto_cursor_tool.is_some_and(|_| pointer.is_some_and(|p| !over_zoom(p))) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
    } else if roto_brush_active && pointer.is_some_and(|p| !over_zoom(p)) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
    }
    // Hit-test where the drag began, not where the pointer has drifted by the
    // time egui reports drag_started; otherwise a near miss becomes a pan.
    let drag_origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
    let pan_blocked = block_pan || roto_paint_active || roto_brush_active;
    let shift_select = !pan_blocked && mask.is_some() && ui.input(|i| i.modifiers.shift);
    if picker.is_some() && resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(p) = drag_origin.filter(|p| tentative_rect.contains(*p) && !over_zoom(*p)) {
            st.color_pick_origin = Some(p);
            st.color_pick_rect = Some(Rect::from_two_pos(p, p));
        }
    }
    if let (Some(origin), Some(p)) = (st.color_pick_origin, pointer) {
        if st.color_pick_rect.is_some() {
            st.color_pick_rect = Some(Rect::from_two_pos(origin, p));
        }
    }
    if roto_paint_active && picker.is_none() && resp.drag_started_by(egui::PointerButton::Primary) {
        if let (Some(node), Some(p)) = (mask.as_deref_mut(), drag_origin) {
            if !over_zoom(p) && tentative_rect.contains(p) {
                let pos = normalised_point(p, tentative_rect, &st.edit_map);
                let pos = snapped_paint_position(node, image, pos);
                if engine::roto::begin_paint_stroke(node, pos, full_size, frame, *auto_key) {
                    changed = true;
                }
                st.roto_paint = Some((node.id, pos));
            }
        }
    }
    if roto_brush_active && picker.is_none() && resp.drag_started_by(egui::PointerButton::Primary) {
        if let (Some(node), Some(p)) = (mask.as_deref_mut(), drag_origin) {
            if !over_zoom(p) && tentative_rect.contains(p) {
                let pos = normalised_point(p, tentative_rect, &st.edit_map);
                if engine::roto_brush::begin_stroke(node, pos, full_size, frame, *auto_key) {
                    changed = true;
                }
                st.roto_brush_paint = Some((node.id, pos));
            }
        }
    }
    if !pan_blocked && st.roto_paint.is_none() && resp.drag_started_by(egui::PointerButton::Primary) {
        if shift_select && !pointer.map_or(false, over_zoom) {
            // Shift owns the drag: draw a rubber band instead of grabbing a
            // point or panning, even if the press began on top of a handle.
            if let Some(p) = drag_origin {
                st.mask_marquee_origin = Some(p);
                st.mask_marquee = Some(Rect::from_two_pos(p, p));
                st.overlay_drag = None;
            }
        } else if let (Some(node), Some(values), Some(p)) =
            (transform.as_deref(), transform_values, drag_origin)
        {
            if !over_zoom(p) {
                if let Some(kind) = hit_transform_handle(values, p, tentative_rect, transform_pixels) {
                    let pivot = transform_pivot_screen(values, tentative_rect, transform_pixels);
                    st.transform_drag = Some((
                        node.id,
                        TransformDrag {
                            kind,
                            origin: p,
                            pivot,
                            start: values,
                            values,
                            last_pointer_angle: pointer_angle(p, pivot),
                        },
                    ));
                }
            }
        } else if let (Some(node), Some(p)) = (relight.as_deref(), drag_origin) {
            if !over_zoom(p) && hit_relight_handle(node, p, tentative_rect, relight_values) {
                st.relight_drag = Some(node.id);
            }
        } else if let (Some(node), Some(p)) =
            (grid_display.or_else(|| grid.as_deref()), drag_origin)
        {
            if !over_zoom(p) {
                let hit = hit_grid_point(node, p, tentative_rect);
                if let Some(index) = hit {
                    let start = normalized_pos(p, tentative_rect, &EditSpaceMap::identity());
                    let raw_start = grid
                        .as_deref()
                        .and_then(|n| n.points("points").get(index).map(|pt| pt.pos))
                        .unwrap_or(start);
                    st.grid_selection = Some((node.id, index));
                    st.grid_drag = Some(GridDrag {
                        index,
                        start,
                        raw_start,
                    });
                }
            }
        } else if let (Some(values), Some(p)) = (corner_pin_values, drag_origin) {
            if !over_zoom(p) {
                st.overlay_drag = hit_corner_pin_handle(&values, p, tentative_rect);
            }
        } else if let (Some(node), Some(p)) = (ramp.as_deref(), drag_origin) {
            if !over_zoom(p) {
                st.overlay_drag = hit_ramp_handle(node, p, tentative_rect);
            }
        } else if let (Some(node), Some(p)) = (tracker.as_deref(), drag_origin) {
            if !over_zoom(p) {
                st.overlay_drag = hit_track_handle(node, p, tentative_rect, st.zoom, overlay_map);
            }
        } else if let (Some(node), Some(p)) = (mask.as_deref_mut(), drag_origin) {
            if !over_zoom(p) {
                st.roto_shape_drag = None;
                if let Some(drag) = roto_shape_drag_at(node, p, tentative_rect, &st.edit_map) {
                    st.roto_shape_drag = Some(drag);
                    st.overlay_drag = Some(match drag.kind {
                        RotoShapeHandle::Rotate => OverlayDrag::RotoShapeRotate,
                        RotoShapeHandle::Scale => OverlayDrag::RotoShapeScale,
                        RotoShapeHandle::Translate => OverlayDrag::RotoShapeTranslate,
                    });
                } else {
                    let hit = hit_mask_handle(node, p, tentative_rect, st.zoom, &st.edit_map);
                    if roto_plain_drag_selects(node, p, tentative_rect, hit) {
                        // Roto Select tool on empty image space: box-select points
                        // instead of panning. Handles and feathers keep priority.
                        st.mask_marquee_origin = Some(p);
                        st.mask_marquee = Some(Rect::from_two_pos(p, p));
                        st.overlay_drag = None;
                    } else {
                        if let Some(index) = hit.and_then(mask_drag_index) {
                            let already_selected = st.mask_selection.as_ref().is_some_and(
                                |(id, indices)| *id == node.id && indices.contains(&index),
                            );
                            if !already_selected {
                                st.mask_selection = Some((node.id, vec![index]));
                            }
                        }
                        st.overlay_drag = hit;
                    }
                }
            }
        }
    }

    if let (Some(origin), Some(p)) = (st.mask_marquee_origin, pointer) {
        st.mask_marquee = Some(Rect::from_two_pos(origin, p));
    }

    if st.mask_marquee_origin.is_none()
        && st.overlay_drag.is_none()
        && st.grid_drag.is_none()
        && st.transform_drag.is_none()
        && st.relight_drag.is_none()
        && st.roto_paint.is_none()
        && st.roto_brush_paint.is_none()
        && !pan_blocked
        && resp.dragged()
        && !pointer.map_or(false, over_zoom)
    {
        st.pan += resp.drag_delta();
        st.fit = false;
    }
    if resp.double_clicked() {
        st.fit = true;
    }

    let size = Vec2::new(w * st.zoom, h * st.zoom);
    let img_rect = Rect::from_center_size(rect.center() + st.pan, size);
    st.image_rect = img_rect;

    // C / Z act on the green point last clicked in this viewer. They stay
    // local to the canvas so typing C or Z elsewhere cannot reshape a mask.
    if (resp.hovered() || st.overlay_drag.is_some() || st.mask_marquee.is_some())
        && ui.ctx().memory(|m| m.focused().is_none())
    {
        let (make_corner, make_smooth) = ui.input(|i| {
            let plain = !i.modifiers.ctrl
                && !i.modifiers.alt
                && !i.modifiers.shift
                && !i.modifiers.command;
            (
                plain && i.key_pressed(egui::Key::C),
                plain && i.key_pressed(egui::Key::Z),
            )
        });
        if make_corner || make_smooth {
            if let Some((_, indices)) = st.mask_selection.as_ref() {
                if let Some(node) = mask.as_deref_mut() {
                    if node.e("shape") == 0
                        && set_mask_points_smooth(node, indices, make_smooth)
                    {
                        commit_mask_points(node, frame, *auto_key);
                        changed = true;
                    }
                }
            }
        }
    }

    if resp.drag_stopped_by(egui::PointerButton::Primary) {
        if let Some(origin) = st.mask_marquee_origin.take() {
            if let (Some(node), Some(p)) = (mask.as_deref(), pointer) {
                let band = Rect::from_two_pos(origin, p);
                let selected = select_mask_points_in_rect(node, band, img_rect, &st.edit_map);
                st.mask_selection = (!selected.is_empty()).then_some((node.id, selected));
            } else {
                st.mask_selection = None;
            }
            st.mask_marquee = None;
        }
    }

    if let Some((paint_id, _)) = st.roto_brush_paint {
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let (Some(node), Some(p)) = (mask.as_deref_mut(), pointer) {
                if node.id == paint_id && img_rect.contains(p) {
                    let pos = normalised_point(p, img_rect, &st.edit_map);
                    if engine::roto_brush::append_stamp(node, pos, full_size, frame, *auto_key) {
                        changed = true;
                    }
                    st.roto_brush_paint = Some((paint_id, pos));
                }
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            st.roto_brush_paint = None;
        }
    } else if let Some((paint_id, _)) = st.roto_paint {
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let (Some(node), Some(p)) = (mask.as_deref_mut(), pointer) {
                if node.id == paint_id && img_rect.contains(p) {
                    let pos = normalised_point(p, img_rect, &st.edit_map);
                    let pos = snapped_paint_position(node, image, pos);
                    if engine::roto::append_paint_stamp(node, pos, full_size, frame, *auto_key) {
                        changed = true;
                    }
                    st.roto_paint = Some((paint_id, pos));
                }
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            st.roto_paint = None;
        }
    } else if let Some((id, mut drag)) = st.transform_drag {
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let (Some(node), Some(p)) = (transform.as_deref_mut(), pointer) {
                if node.id == id {
                    let (uniform, fine) =
                        ui.input(|i| (i.modifiers.shift, i.modifiers.ctrl || i.modifiers.command));
                    if apply_transform_drag(
                        node,
                        &mut drag,
                        p,
                        transform_pixels,
                        uniform,
                        fine,
                        frame,
                        *auto_key,
                    ) {
                        changed = true;
                    }
                }
            }
        }
        st.transform_drag = if resp.drag_stopped_by(egui::PointerButton::Primary) {
            None
        } else {
            Some((id, drag))
        };
    } else if let Some(id) = st.relight_drag {
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let (Some(node), Some(p)) = (relight.as_deref_mut(), pointer) {
                if node.id == id && apply_relight_drag(node, p, img_rect, frame, *auto_key) {
                    changed = true;
                }
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            st.relight_drag = None;
        }
    } else if let Some(drag) = st.grid_drag {
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let (Some(node), Some(p)) = (grid.as_deref_mut(), pointer) {
                let current = normalized_pos(p, img_rect, &EditSpaceMap::identity());
                if apply_grid_drag_delta(node, drag, current) {
                    commit_mask_points(node, frame, *auto_key);
                    changed = true;
                }
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            st.grid_drag = None;
        }
    } else if let Some(drag) = st.overlay_drag {
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(p) = pointer {
                match drag {
                    OverlayDrag::CornerPin(index) => {
                        if let Some(node) = corner_pin.as_deref_mut() {
                            changed |= apply_corner_pin_drag(
                                node, index, p, img_rect, frame, *auto_key,
                            );
                        }
                    }
                    OverlayDrag::RampStart | OverlayDrag::RampEnd => {
                        if let Some(node) = ramp.as_deref_mut() {
                            apply_ramp_drag(node, drag, p, img_rect);
                            changed = true;
                        }
                    }
                    OverlayDrag::TrackPoint(_) => {
                        if let Some(node) = tracker.as_deref_mut() {
                            apply_track_drag(node, drag, p, img_rect, overlay_map);
                            commit_track_points(node, frame, *auto_key);
                            changed = true;
                        }
                    }
                    OverlayDrag::PatternSize(_) | OverlayDrag::SearchSize(_) => {
                        if let Some(node) = tracker.as_deref_mut() {
                            changed |= apply_track_size_drag(node, drag, p, img_rect, st.zoom, overlay_map);
                        }
                    }
                    _ => {
                        if let Some(node) = mask.as_deref_mut() {
                            let mirror = !ui.input(|i| i.modifiers.alt);
                            let selection = st
                                .mask_selection
                                .as_ref()
                                .filter(|(id, _)| node.id == *id)
                                .map(|(_, indices)| indices.as_slice())
                                .unwrap_or(&[]);
                            apply_overlay_drag(
                                node,
                                drag,
                                p,
                                img_rect,
                                st.zoom,
                                mirror,
                                selection,
                                &st.edit_map,
                                st.roto_shape_drag,
                            );
                            commit_mask_points(node, frame, *auto_key);
                            commit_roto_shapes(node, frame, *auto_key);
                            changed = true;
                        }
                    }
                }
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            st.overlay_drag = None;
            st.roto_shape_drag = None;
        }
    } else if !roto_paint_active && resp.secondary_clicked() && !block_pan {
        if let (Some(node), Some(p)) = (mask.as_deref_mut(), pointer) {
            if !over_zoom(p) && img_rect.contains(p) {
                if let Some(OverlayDrag::Point(index)) =
                    hit_mask_handle(node, p, img_rect, st.zoom, &st.edit_map)
                {
                    if remove_mask_point(node, index) {
                        if let Some((id, indices)) = st.mask_selection.as_mut() {
                            if *id == node.id {
                                indices.retain(|i| *i != index);
                                for i in indices.iter_mut() {
                                    if *i > index {
                                        *i -= 1;
                                    }
                                }
                                if indices.is_empty() {
                                    let remaining = node.points("points").len().saturating_sub(1);
                                    indices.push(index.min(remaining));
                                }
                            }
                        }
                        commit_mask_points(node, frame, *auto_key);
                        changed = true;
                    }
                }
            }
        }
    } else if !roto_paint_active && resp.clicked() && !block_pan {
        if let (Some(node), Some(p)) = (mask.as_deref_mut(), pointer) {
            if !over_zoom(p) && img_rect.contains(p) {
                let shift_click = ui.input(|i| i.modifiers.shift);
                if roto_shape_drag_at(node, p, img_rect, &st.edit_map).is_some() {
                    // A press on the rotate/scale/translate gizmo is not a new point.
                } else if roto_close_click(node, p, img_rect, st.zoom, &st.edit_map) {
                    engine::roto::close_active(node);
                    st.mask_selection = Some((node.id, vec![0]));
                    changed = true;
                } else if let Some(hit) = hit_mask_handle(node, p, img_rect, st.zoom, &st.edit_map) {
                    if let Some(index) = mask_drag_index(hit) {
                        if shift_click {
                            toggle_mask_point_selection(st, node.id, index);
                        } else {
                            st.mask_selection = Some((node.id, vec![index]));
                        }
                    }
                } else if !shift_click {
                    let index = add_mask_point(node, p, img_rect, &st.edit_map);
                    st.mask_selection = Some((node.id, vec![index]));
                    commit_mask_points(node, frame, *auto_key);
                    changed = true;
                }
            }
        } else if let (Some(node), Some(p)) = (tracker.as_deref_mut(), pointer) {
            if !over_zoom(p)
                && matches!(node.kind, NodeKind::Tracking2D | NodeKind::CameraTracker3D)
                && img_rect.contains(p)
                && hit_track_handle(node, p, img_rect, st.zoom, overlay_map).is_none()
            {
                add_track_point(node, p, img_rect, overlay_map);
                commit_track_points(node, frame, *auto_key);
                changed = true;
            }
        }
    }

    // checkerboard
    if st.checker && (tex.is_some() || gpu.is_some()) {
        paint_checkerboard(&painter, rect, img_rect);
    }

    if let Some((frame, backend)) = gpu {
        // Draw the transient float texture with the display shader. egui has
        // already set the viewport to this callback's rectangle, so the
        // callback only needs to bind the texture and draw the quad pair.
        if let Some(cb) = backend.paint_callback(
            frame,
            img_rect,
            st.exposure,
            if st.lut { 2.2 } else { st.gamma },
            st.channel,
            st.alpha_state,
        ) {
            painter.add(cb);
        } else if let Some(t) = tex {
            painter.image(
                t.id(),
                img_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        painter.rect_stroke(
            img_rect,
            0.0,
            Stroke::new(1.0_f32, Color32::from_rgb(80, 80, 80)),
        );
    } else if let Some(t) = tex {
        painter.image(
            t.id(),
            img_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        painter.rect_stroke(
            img_rect,
            0.0,
            Stroke::new(1.0_f32, Color32::from_rgb(80, 80, 80)),
        );
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "No viewer selected — double-click a node",
            egui::FontId::proportional(theme::scaled(12.0)),
            theme::TEXT_FAINT,
        );
    }

    if (tex.is_some() || gpu.is_some()) && dw > 0 && dh > 0 && img_rect.is_positive() {
        painter.text(
            format_label_pos(img_rect, rect),
            egui::Align2::RIGHT_BOTTOM,
            format_label(dw, dh),
            egui::FontId::proportional(theme::scaled(10.0)),
            theme::TEXT_DIM,
        );
    }

    if let Some(band) = st.mask_marquee {
        painter.rect_filled(
            band,
            0.0,
            Color32::from_rgba_unmultiplied(90, 200, 110, 32),
        );
        painter.rect_stroke(
            band,
            0.0,
            Stroke::new(1.0_f32, Color32::from_rgb(90, 200, 110)),
        );
    }
    let selected_mask_points: Vec<usize> = st
        .mask_selection
        .as_ref()
        .filter(|(id, _)| mask.as_deref().is_some_and(|node| node.id == *id))
        .map(|(_, indices)| indices.clone())
        .unwrap_or_default();
    let crop_now = Instant::now();
    if let Some(node) = crop.filter(|node| st.crop_overlay_active(node.id, crop_now)) {
        paint_crop_overlay(&painter, node, img_rect, full_size);
        // Keep repainting until the quiet-period expiry, otherwise egui could
        // freeze the last grey frame on screen after the final slider edit.
        ui.ctx().request_repaint();
    }
    paint_mask_overlay(
        &painter,
        mask.as_deref(),
        img_rect,
        st.zoom,
        &selected_mask_points,
        &st.edit_map,
    );
    paint_roto_shape_pivots(&painter, mask.as_deref(), img_rect, &st.edit_map);
    paint_roto_strokes(&painter, mask.as_deref(), img_rect, st.zoom);
    paint_roto_brush_strokes(&painter, mask.as_deref(), img_rect, st.zoom);
    paint_grid_overlay(
        &painter,
        grid_display.or_else(|| grid.as_deref()),
        img_rect,
        st.grid_selection.map(|(_, i)| i),
    );
    paint_ramp_overlay(&painter, ramp.as_deref(), img_rect);
    paint_corner_pin_overlay(
        &painter,
        corner_pin_values,
        img_rect,
        match st.overlay_drag {
            Some(OverlayDrag::CornerPin(i)) => Some(i),
            _ => None,
        },
    );
    paint_track_overlay(&painter, tracker.as_deref(), img_rect, st.zoom, frame, overlay_map);
    paint_camera_solve_overlay(&painter, camera_solve, img_rect, frame);
    if let Some((title, done, total)) = render_progress {
        paint_compute_progress(&painter, img_rect, title, "Writing frames", *done, *total);
    } else if let Some((stage, done, total)) = camera_solve_progress {
        paint_compute_progress(&painter, img_rect, "CAMERA Solving", stage, *done, *total);
    } else if let Some((stage, done, total)) = contact_sheet_progress {
        paint_compute_progress(
            &painter,
            img_rect,
            "CONTACT SHEET Building",
            stage,
            *done,
            *total,
        );
    }
    let gizmo_values = st
        .transform_drag
        .as_ref()
        .filter(|(id, _)| transform_id == Some(*id))
        .map(|(_, drag)| drag.values)
        .or(transform_values);
    if let Some(values) = gizmo_values {
        paint_transform_overlay(
            &painter,
            values,
            img_rect,
            transform_pixels,
            st.transform_drag.map(|(_, drag)| drag.kind),
            transform_label.as_deref(),
        );
    }
    paint_relight_overlay(
        &painter,
        relight.as_deref(),
        img_rect,
        st.relight_drag.is_some(),
        relight_values,
    );
    if let (Some(tex), Some((crop, point, search, pattern)), Some(inset), Some(node)) =
        (tex, zoom, zoom_inset, tracker.as_deref())
    {
        paint_tracker_zoom(&painter, tex, node, frame, inset, crop, point, search, pattern);
    }

    // pixel probe
    *hover = None;
    if let (Some(img), Some(p)) = (image, pointer) {
        if img_rect.contains(p) && st.zoom > 0.0 && !over_zoom(p) {
            let cx = ((p.x - img_rect.left()) / st.zoom).floor() as isize;
            let cy = ((p.y - img_rect.top()) / st.zoom).floor() as isize;
            if cx >= 0 && cy >= 0 && (cx as usize) < dw && (cy as usize) < dh {
                // Convert logical coordinates to the resolution of the texture
                // currently displayed, which may be a proxy.
                let px = (cx as f32 * iw.max(1) as f32 / dw.max(1) as f32)
                    .floor() as usize;
                let py = (cy as f32 * ih.max(1) as f32 / dh.max(1) as f32)
                    .floor() as usize;
                *hover = Some((
                    cx as usize,
                    cy as usize,
                    img.pixel_at(px.min(iw.saturating_sub(1)), py.min(ih.saturating_sub(1))),
                ));
            }
        }
    }

    // zoom indicator, bottom right
    let ztxt = format!("{:.0}%", st.zoom * 100.0);
    painter.text(
        rect.right_bottom() + Vec2::new(-8.0, -6.0),
        egui::Align2::RIGHT_BOTTOM,
        ztxt,
        egui::FontId::monospace(theme::scaled(9.5)),
        theme::TEXT_FAINT,
    );

    if let (Some(tool), Some(p)) = (roto_cursor_tool, pointer) {
        if rect.contains(p) && !over_zoom(p) {
            paint_roto_tool_cursor(&painter, tool, p);
        }
    }

    if picker.is_none() {
        resp.context_menu(|ui| {
            ui.set_min_width(250.0);
            if grid.is_some() {
                ui.menu_button("Animation", |ui| {
                    if ui.button("Edit Expression…").clicked() {
                        if let Some(node) = grid.as_deref() {
                            let (text, language) = node
                                .param("points")
                                .map(|p| {
                                    (
                                        p.expression.clone().unwrap_or_default(),
                                        p.expression_language,
                                    )
                                })
                                .unwrap_or((String::new(), ExpressionLanguage::Native));
                            open_expression_editor(ui, node.id, "points", &text, language);
                        }
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Set Key at Frame").clicked() {
                        if let Some(node) = grid.as_deref_mut() {
                            changed |= key_grid_points(node, frame);
                        }
                        ui.close_menu();
                    }
                    if ui.button("Clear Expression").clicked() {
                        if let Some(node) = grid.as_deref_mut() {
                            changed |= clear_grid_expression(node);
                        }
                        ui.close_menu();
                    }
                });
                ui.separator();
            }
            ui.label(egui::RichText::new("Layout").weak().small());
            for option in crate::ui::viewport3d::ViewLayout::ALL {
                if ui
                    .selectable_label(*layout == option, option.label())
                    .clicked()
                {
                    *layout = option;
                    ui.close_menu();
                }
            }
        });
    }

    if picker.is_some() {
        if let Some(band) = st.color_pick_rect {
            painter.rect_filled(
                band,
                0.0,
                Color32::from_rgba_unmultiplied(90, 200, 110, 32),
            );
            painter.rect_stroke(
                band,
                0.0,
                Stroke::new(1.5_f32, Color32::from_rgb(90, 200, 110)),
            );
        }
        painter.rect_filled(
            Rect::from_min_size(rect.left_top() + Vec2::new(8.0, 8.0), Vec2::new(268.0, 22.0)),
            3.0,
            Color32::from_rgba_unmultiplied(24, 24, 24, 220),
        );
        painter.text(
            rect.left_top() + Vec2::new(16.0, 13.0),
            egui::Align2::LEFT_TOP,
            "Click a pixel or drag a region to average · Esc/right-click cancels",
            egui::FontId::proportional(theme::scaled(9.5)),
            Color32::from_rgb(236, 236, 220),
        );

        if resp.secondary_clicked() {
            actions.push(Action::CancelColorPick);
            st.clear_color_pick();
        }
        if resp
            .drag_stopped_by(egui::PointerButton::Primary)
            && picker.is_some()
        {
            if let (Some(target), Some(origin), Some(p)) =
                (picker, st.color_pick_origin.take(), pointer)
            {
                let band = Rect::from_two_pos(origin, p);
                if let Some((start, end)) =
                    color_pick_bounds(band, img_rect, st.zoom, [dw, dh], [iw, ih])
                {
                    if let Some(img) = image {
                        actions.push(Action::ApplyPickedColor(
                            target.node,
                            target.key.clone(),
                            average_color_region(img, start, end),
                        ));
                    }
                }
            }
            st.clear_color_pick();
        }
        if let (Some(target), Some((_, _, pixel))) = (picker, *hover) {
            if resp.clicked() && !resp.drag_stopped_by(egui::PointerButton::Primary) {
                actions.push(Action::ApplyPickedColor(
                    target.node,
                    target.key.clone(),
                    unpremultiply(pixel),
                ));
            }
        }
    }
    if let (Some(node), Some((cx, cy, _))) = (crypto_picker, *hover) {
        if resp.clicked() && dw > 0 && dh > 0 {
            actions.push(Action::ApplyCryptoPick(
                node,
                [
                    (cx as f32 + 0.5) / dw as f32,
                    (cy as f32 + 0.5) / dh as f32,
                ],
            ));
        }
    }
    if crypto_picker.is_some() && resp.secondary_clicked() {
        actions.push(Action::CancelColorPick);
    }
    changed
}

fn mask_indices(shape: usize, len: usize) -> Vec<usize> {
    if len == 0 {
        Vec::new()
    } else if shape == 0 {
        (0..len).collect()
    } else {
        vec![0, (len - 1).min(2)]
    }
}

fn screen_pos(pos: [f32; 2], img_rect: Rect, map: &EditSpaceMap) -> Pos2 {
    let p = map.to_viewer(pos);
    Pos2::new(
        img_rect.left() + p[0] * img_rect.width(),
        img_rect.top() + p[1] * img_rect.height(),
    )
}

fn normalized_pos(p: Pos2, img_rect: Rect, map: &EditSpaceMap) -> [f32; 2] {
    crate::engine::tracking::clamp_track_position(map.to_node([
        (p.x - img_rect.left()) / img_rect.width().max(1.0),
        (p.y - img_rect.top()) / img_rect.height().max(1.0),
    ]))
}

/// Move one GridWarp control point from a viewer position. Returns false when
/// the drag did not change the mesh, so callers can avoid spurious keys.
#[cfg(test)]
fn apply_grid_drag(node: &mut Node, index: usize, p: Pos2, img_rect: Rect) -> bool {
    let pos = normalized_pos(p, img_rect, &EditSpaceMap::identity());
    let mut points = node.points("points");
    let Some(point) = points.get_mut(index) else {
        return false;
    };
    if (point.pos[0] - pos[0]).abs() < 1e-6 && (point.pos[1] - pos[1]).abs() < 1e-6 {
        return false;
    }
    point.pos = pos;
    node.set_points("points", points);
    true
}

/// Apply a viewer drag relative to the evaluated point that was grabbed.
/// Editing the authored mesh by a delta keeps Wiggle/Wave offsets from being
/// accumulated into the stored points every time the artist drags.
fn apply_grid_drag_delta(node: &mut Node, drag: GridDrag, current: [f32; 2]) -> bool {
    let pos = crate::engine::tracking::clamp_track_position([
        drag.raw_start[0] + current[0] - drag.start[0],
        drag.raw_start[1] + current[1] - drag.start[1],
    ]);
    let mut points = node.points("points");
    let Some(point) = points.get_mut(drag.index) else {
        return false;
    };
    if (point.pos[0] - pos[0]).abs() < 1e-6 && (point.pos[1] - pos[1]).abs() < 1e-6 {
        return false;
    }
    point.pos = pos;
    node.set_points("points", points);
    true
}

/// Colour swatches expect straight colour. Noda's images store premultiplied
/// linear float RGBA, so undo the alpha multiply before writing a picked value.
fn unpremultiply(p: [f32; 4]) -> [f32; 4] {
    if p[3] > 1e-5 {
        [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
    } else {
        p
    }
}

#[cfg(test)]
fn sample_color(img: &Image, x: usize, y: usize) -> [f32; 4] {
    unpremultiply(img.pixel_at(x, y))
}

/// Convert a screen-space picker rectangle into inclusive image-pixel bounds.
/// The viewer lays out the logical full-resolution frame, while the texture may
/// be a proxy, so both scales are applied before touching image data.
fn color_pick_bounds(
    band: Rect,
    img_rect: Rect,
    zoom: f32,
    full_size: [usize; 2],
    image_size: [usize; 2],
) -> Option<([usize; 2], [usize; 2])> {
    if zoom <= 0.0 || full_size[0] == 0 || full_size[1] == 0 {
        return None;
    }
    let band = band.intersect(img_rect);
    if !band.is_positive() {
        return None;
    }
    let [dw, dh] = full_size;
    let [iw, ih] = image_size;
    let x0 = ((band.left() - img_rect.left()) / zoom).floor().max(0.0) as usize;
    let y0 = ((band.top() - img_rect.top()) / zoom).floor().max(0.0) as usize;
    let x1 = ((band.right() - img_rect.left()) / zoom).ceil() as usize;
    let y1 = ((band.bottom() - img_rect.top()) / zoom).ceil() as usize;
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let x0 = x0.min(dw.saturating_sub(1));
    let y0 = y0.min(dh.saturating_sub(1));
    let x1 = x1.clamp(x0.saturating_add(1), dw);
    let y1 = y1.clamp(y0.saturating_add(1), dh);
    let px0 = x0 * iw / dw.max(1);
    let py0 = y0 * ih / dh.max(1);
    let px1 = ((x1 * iw).div_ceil(dw.max(1))).clamp(px0.saturating_add(1), iw);
    let py1 = ((y1 * ih).div_ceil(dh.max(1))).clamp(py0.saturating_add(1), ih);
    if px0 >= px1 || py0 >= py1 {
        return None;
    }
    Some(([px0, py0], [px1, py1]))
}

/// Average the straight RGBA colour of every pixel in an image region.
fn average_color_region(img: &Image, start: [usize; 2], end: [usize; 2]) -> [f32; 4] {
    let mut sum = [0.0_f64; 4];
    let mut count = 0_u64;
    for y in start[1]..end[1].min(img.h) {
        for x in start[0]..end[0].min(img.w) {
            let p = unpremultiply(img.pixel_at(x, y));
            for c in 0..4 {
                sum[c] += p[c] as f64;
            }
            count += 1;
        }
    }
    if count == 0 {
        return [0.0; 4];
    }
    let n = count as f64;
    [
        (sum[0] / n) as f32,
        (sum[1] / n) as f32,
        (sum[2] / n) as f32,
        (sum[3] / n) as f32,
    ]
}

/// +1 for clockwise paths in screen coordinates, where the outward normal is
/// the right-hand normal of the tangent.
fn mask_winding_sign(points: &[MaskPoint], img_rect: Rect, map: &EditSpaceMap) -> f32 {
    let path = ops::mask_path(points, 8);
    let mut area = 0.0;
    for seg in path.windows(2) {
        let a = screen_pos(seg[0], img_rect, map);
        let b = screen_pos(seg[1], img_rect, map);
        area += a.x * b.y - b.x * a.y;
    }
    if area >= 0.0 { 1.0 } else { -1.0 }
}

fn outward_normal(a: Pos2, b: Pos2, winding: f32) -> Vec2 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = (dx * dx + dy * dy).sqrt().max(1e-6);
    Vec2::new(dy / len, -dx / len) * winding
}

fn mask_outward_normal(
    points: &[MaskPoint],
    i: usize,
    img_rect: Rect,
    winding: f32,
    map: &EditSpaceMap,
) -> Vec2 {
    let n = points.len();
    let prev = screen_pos(points[(i + n - 1) % n].pos, img_rect, map);
    let next = screen_pos(points[(i + 1) % n].pos, img_rect, map);
    outward_normal(prev, next, winding)
}

fn feather_screen_width(node: &Node, point: &MaskPoint, min_dim: f32, zoom: f32) -> f32 {
    if !engine::roto::feather_enabled(node) {
        return 0.0;
    }
    node.f("softness").max(0.0) * zoom + point.falloff.max(0.0) * min_dim
}

fn push_mask_hit(
    hits: &mut Vec<(f32, OverlayDrag)>,
    p: Pos2,
    target: Pos2,
    radius: f32,
    drag: OverlayDrag,
) {
    let distance = target.distance(p);
    if distance <= radius {
        // Normalise by radius so a tight target can win over a generous one.
        hits.push((distance / radius, drag));
    }
}

fn hit_mask_handle(
    node: &Node,
    p: Pos2,
    img_rect: Rect,
    zoom: f32,
    map: &EditSpaceMap,
) -> Option<OverlayDrag> {
    let points = roto_overlay_points(node, roto_aspect(img_rect));
    if points.is_empty() {
        return None;
    }
    let min_dim = img_rect.width().min(img_rect.height()).max(1.0);
    let feather_on = engine::roto::feather_enabled(node);
    let mut hits: Vec<(f32, OverlayDrag)> = Vec::new();

    if node.e("shape") == 0 {
        for i in 0..points.len() {
            let point = &points[i];
            let prev = points[(i + points.len() - 1) % points.len()].pos;
            let next = points[(i + 1) % points.len()].pos;
            let (in_off, out_off) = point.effective_handles(prev, next);
            let center = screen_pos(point.pos, img_rect, map);
            let in_offset = map.to_viewer_vector(in_off);
            let out_offset = map.to_viewer_vector(out_off);
            let in_pos = center
                + Vec2::new(in_offset[0] * img_rect.width(), in_offset[1] * img_rect.height());
            let out_pos = center
                + Vec2::new(out_offset[0] * img_rect.width(), out_offset[1] * img_rect.height());
            push_mask_hit(&mut hits, p, in_pos, MASK_HANDLE_HIT, OverlayDrag::InHandle(i));
            push_mask_hit(
                &mut hits,
                p,
                out_pos,
                MASK_HANDLE_HIT,
                OverlayDrag::OutHandle(i),
            );
        }
        let winding = mask_winding_sign(&points, img_rect, map);
        for i in 0..points.len() {
            let point = &points[i];
            push_mask_hit(
                &mut hits,
                p,
                screen_pos(point.pos, img_rect, map),
                MASK_POINT_HIT,
                OverlayDrag::Point(i),
            );
            let center = screen_pos(point.pos, img_rect, map);
            if feather_on {
                let normal = mask_outward_normal(&points, i, img_rect, winding, map);
                let tip = center + normal * feather_screen_width(node, point, min_dim, zoom);
                push_mask_hit(
                    &mut hits,
                    p,
                    tip,
                    MASK_FEATHER_HIT,
                    OverlayDrag::Feather(i),
                );
            }
        }
    } else {
        for i in mask_indices(node.e("shape"), points.len()) {
            let point = &points[i];
            let center = screen_pos(point.pos, img_rect, map);
            push_mask_hit(&mut hits, p, center, MASK_POINT_HIT, OverlayDrag::Point(i));
            if feather_on {
                let tip =
                    center + Vec2::new(feather_screen_width(node, point, min_dim, zoom), 0.0);
                push_mask_hit(
                    &mut hits,
                    p,
                    tip,
                    MASK_FEATHER_HIT,
                    OverlayDrag::Feather(i),
                );
            }
        }
    }

    hits.into_iter()
        .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, drag)| drag)
}

fn segment_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let length_sq = ab.length_sq();
    if length_sq < 1e-6 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / length_sq).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn hit_grid_point(node: &Node, p: Pos2, img_rect: Rect) -> Option<usize> {
    let mut best = None;
    for (i, point) in node.points("points").iter().enumerate() {
        let d = screen_pos(point.pos, img_rect, &EditSpaceMap::identity()).distance(p);
        if d <= 9.0 && best.map(|(_, bd)| d < bd).unwrap_or(true) {
            best = Some((i, d));
        }
    }
    best.map(|(i, _)| i)
}

/// Screen-space geometry of the Transform gizmo. The overlay is drawn in the
/// transformed image space: handles move, rotate and scale with the content
/// they control, so the ring stays wrapped around the same part of the plate.
#[derive(Clone, Copy)]
struct TransformShape {
    center: Pos2,
    top: Pos2,
    right: Pos2,
    bottom: Pos2,
    left: Pos2,
    ring: [Pos2; 48],
}

fn transform_gizmo_radius(img_rect: Rect) -> f32 {
    // Half the old 0.22 / 40..140 ring. The hit band is unchanged, so the
    // smaller painted ring is just as easy to grab, and the lever arm is
    // shorter precisely because the drag response was halved again.
    (img_rect.width().min(img_rect.height()) * 0.11).clamp(20.0, 70.0)
}

fn rotate_screen_vec(v: Vec2, angle_deg: f32) -> Vec2 {
    let a = angle_deg.to_radians();
    let (s, c) = a.sin_cos();
    Vec2::new(v.x * c - v.y * s, v.x * s + v.y * c)
}

/// Transform translation is authored in project pixels and the renderer
/// scales it for proxy previews, so the gizmo uses the viewer's logical zoom
/// rather than the texture resolution.
fn transform_pixel_scale(zoom: f32) -> Vec2 {
    Vec2::splat(zoom)
}

fn transform_pivot_screen(values: TransformGizmoValues, img_rect: Rect, pixels: Vec2) -> Pos2 {
    screen_pos(
        [values.center_x, values.center_y],
        img_rect,
        &EditSpaceMap::identity(),
    ) + Vec2::new(values.x * pixels.x, values.y * pixels.y)
}

fn transform_shape(values: TransformGizmoValues, img_rect: Rect, pixels: Vec2) -> TransformShape {
    let center = transform_pivot_screen(values, img_rect, pixels);
    let radius = transform_gizmo_radius(img_rect);
    let sx = values.scale_x.abs().max(0.001);
    let sy = values.scale_y.abs().max(0.001);
    let at = |x: f32, y: f32| center + rotate_screen_vec(Vec2::new(x * sx, y * sy), values.angle);
    let mut ring = [center; 48];
    let ring_len = ring.len();
    for (i, p) in ring.iter_mut().enumerate() {
        let t = i as f32 * std::f32::consts::TAU / ring_len as f32;
        *p = at(radius * t.cos(), radius * t.sin());
    }
    TransformShape {
        center,
        top: at(0.0, -radius),
        right: at(radius, 0.0),
        bottom: at(0.0, radius),
        left: at(-radius, 0.0),
        ring,
    }
}

fn pointer_angle(p: Pos2, pivot: Pos2) -> f32 {
    (p.y - pivot.y).atan2(p.x - pivot.x)
}

fn hit_transform_handle(
    values: TransformGizmoValues,
    p: Pos2,
    img_rect: Rect,
    pixels: Vec2,
) -> Option<TransformHandle> {
    let shape = transform_shape(values, img_rect, pixels);
    let mut best: Option<(f32, TransformHandle)> = None;
    for (pos, kind) in [
        (shape.center, TransformHandle::Move),
        (shape.top, TransformHandle::Rotate),
        (shape.right, TransformHandle::ScaleX),
        (shape.bottom, TransformHandle::ScaleY),
        (shape.left, TransformHandle::ScaleAll),
    ] {
        let distance = pos.distance(p);
        if distance <= TRANSFORM_HANDLE_HIT
            && best.map(|(bd, _)| distance < bd).unwrap_or(true)
        {
            best = Some((distance, kind));
        }
    }
    if let Some((_, kind)) = best {
        return Some(kind);
    }
    for i in 0..shape.ring.len() {
        let a = shape.ring[i];
        let b = shape.ring[(i + 1) % shape.ring.len()];
        if segment_distance(p, a, b) <= TRANSFORM_RING_HIT {
            return Some(TransformHandle::Rotate);
        }
    }
    None
}

/// Screen position of the Relight2D lamp. Stored coordinates are normalised
/// image coordinates; the renderer snaps them to the nearest border too.
fn relight_handle_screen(node: &Node, img_rect: Rect, values: Option<RelightGizmoValues>) -> Pos2 {
    let fallback = RelightGizmoValues::from_node(node);
    let values = values.unwrap_or(fallback);
    let [x, y] = engine::relight::snap_to_border(values.x, values.y);
    Pos2::new(
        img_rect.left() + x * img_rect.width(),
        img_rect.top() + y * img_rect.height(),
    )
}

fn hit_relight_handle(
    node: &Node,
    p: Pos2,
    img_rect: Rect,
    values: Option<RelightGizmoValues>,
) -> bool {
    if !img_rect.is_positive() {
        return false;
    }
    relight_handle_screen(node, img_rect, values).distance(p) <= RELIGHT_HANDLE_HIT
}

fn set_relight_param(
    node: &mut Node,
    key: &str,
    value: f32,
    frame: i32,
    auto_key: bool,
) -> bool {
    let Some(p) = node.param_mut(key) else {
        return false;
    };
    let value = value.clamp(p.min, p.max);
    if (p.value.as_f32() - value).abs() < 1e-5 && p.expression.is_none() {
        return false;
    }
    let before = p.value.clone();
    p.value = Value::Float(value);
    if p.expression.is_some() {
        p.expression = None;
        p.expression_language = ExpressionLanguage::Native;
    }
    let _ = auto_key_edit(p, frame, auto_key, &before);
    true
}

/// Move the lamp to the nearest image border. Dragging inside the frame lets
/// the artist choose which edge the lamp should travel along.
fn apply_relight_drag(
    node: &mut Node,
    p: Pos2,
    img_rect: Rect,
    frame: i32,
    auto_key: bool,
) -> bool {
    if !img_rect.is_positive() {
        return false;
    }
    let x = ((p.x - img_rect.left()) / img_rect.width()).clamp(0.0, 1.0);
    let y = ((p.y - img_rect.top()) / img_rect.height()).clamp(0.0, 1.0);
    let [x, y] = engine::relight::snap_to_border(x, y);
    let mut changed = false;
    changed |= set_relight_param(node, "light_x", x, frame, auto_key);
    changed |= set_relight_param(node, "light_y", y, frame, auto_key);
    changed
}

fn paint_relight_overlay(
    painter: &egui::Painter,
    node: Option<&Node>,
    img_rect: Rect,
    active: bool,
    values: Option<RelightGizmoValues>,
) {
    let Some(node) = node else { return };
    if !img_rect.is_positive() {
        return;
    }
    let at = relight_handle_screen(node, img_rect, values);
    let outline = Stroke::new(1.5_f32, Color32::from_rgb(16, 52, 56));
    let centre = Pos2::new(img_rect.center().x, img_rect.center().y);
    let stem = Stroke::new(
        1.0_f32,
        Color32::from_rgba_unmultiplied(10, 224, 224, 90),
    );
    painter.line_segment([centre, at], stem);
    painter.circle_stroke(at, RELIGHT_HANDLE_RADIUS + 1.0, outline);
    painter.circle_filled(at, RELIGHT_HANDLE_RADIUS, RELIGHT_HANDLE_COLOR);
    if active {
        painter.circle_stroke(
            at,
            RELIGHT_HANDLE_RADIUS + 4.0,
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(10, 224, 224, 160)),
        );
    }
}

fn set_transform_param(
    node: &mut Node,
    key: &str,
    value: f32,
    frame: i32,
    auto_key: bool,
) -> bool {
    let Some(p) = node.param_mut(key) else {
        return false;
    };
    let value = value.clamp(p.min, p.max);
    if (p.value.as_f32() - value).abs() < 1e-5 && p.expression.is_none() {
        return false;
    }
    let before = p.value.clone();
    p.value = Value::Float(value);
    if p.expression.is_some() {
        p.expression = None;
        p.expression_language = ExpressionLanguage::Native;
    }
    let _ = auto_key_edit(p, frame, auto_key, &before);
    true
}

/// Ctrl/Cmd intentionally softens the otherwise exact 1:1 gesture. Normal
/// drags return `target` unchanged, so the grabbed handle lands on the cursor.
fn transform_pointer_target(target: f32, start: f32, fine: bool) -> f32 {
    if fine {
        start + (target - start) * TRANSFORM_FINE_DAMPING
    } else {
        target
    }
}

fn apply_transform_drag(
    node: &mut Node,
    drag: &mut TransformDrag,
    p: Pos2,
    pixels: Vec2,
    uniform: bool,
    fine: bool,
    frame: i32,
    auto_key: bool,
) -> bool {
    let start = drag.start;
    let pixels = Vec2::new(pixels.x.max(0.001), pixels.y.max(0.001));
    match drag.kind {
        TransformHandle::Move => {
            // `origin` is the pointer at press and `pivot` is the centre at
            // press. Keeping both fixed makes the grab offset constant:
            // moving the pointer N pixels moves the centre N pixels.
            let target_x = start.x + (p.x - drag.origin.x) / pixels.x;
            let target_y = start.y + (p.y - drag.origin.y) / pixels.y;
            let moved_x = set_transform_param(
                node,
                "x",
                transform_pointer_target(target_x, start.x, fine),
                frame,
                auto_key,
            );
            let moved_y = set_transform_param(
                node,
                "y",
                transform_pointer_target(target_y, start.y, fine),
                frame,
                auto_key,
            );
            drag.values.x = node.f("x");
            drag.values.y = node.f("y");
            moved_x || moved_y
        }
        TransformHandle::Rotate => {
            let angle = pointer_angle(p, drag.pivot);
            let mut delta = angle - drag.last_pointer_angle;
            while delta > std::f32::consts::PI {
                delta -= std::f32::consts::TAU;
            }
            while delta < -std::f32::consts::PI {
                delta += std::f32::consts::TAU;
            }
            // Accumulate 1:1 deltas, not a damped fraction. Keeping the last
            // pointer angle lets a drag continue past half a turn instead of
            // folding back to the shortest arc.
            drag.last_pointer_angle = angle;
            let target = drag.values.angle + delta.to_degrees();
            let changed = set_transform_param(
                node,
                "angle",
                transform_pointer_target(target, drag.values.angle, fine),
                frame,
                auto_key,
            );
            drag.values.angle = node.f("angle");
            changed
        }
        TransformHandle::ScaleX | TransformHandle::ScaleY | TransformHandle::ScaleAll => {
            let (target_x, target_y) = if drag.kind == TransformHandle::ScaleAll {
                let start_dist = drag.origin.distance(drag.pivot);
                let now = p.distance(drag.pivot);
                if start_dist < 1e-3 {
                    return false;
                }
                // Magnitudes keep the scale positive when the pointer passes
                // through the pivot; a negative scale has no meaning here.
                let ratio = now / start_dist;
                (start.scale_x * ratio, start.scale_y * ratio)
            } else {
                let a = start.angle.to_radians();
                let axis = if drag.kind == TransformHandle::ScaleY {
                    Vec2::new(-a.sin(), a.cos())
                } else {
                    Vec2::new(a.cos(), a.sin())
                };
                let start_proj = (drag.origin - drag.pivot).dot(axis);
                let now = (p - drag.pivot).dot(axis);
                if start_proj.abs() < 1e-3 {
                    return false;
                }
                // The handle sits at `radius * scale` along this axis, so
                // this ratio puts it exactly at the pointer projection. The
                // magnitude keeps the scale positive if the pointer crosses
                // the pivot — a negative scale is not a valid transform.
                let ratio = (now / start_proj).abs();
                if uniform {
                    (start.scale_x * ratio, start.scale_y * ratio)
                } else if drag.kind == TransformHandle::ScaleX {
                    (start.scale_x * ratio, start.scale_y)
                } else {
                    (start.scale_x, start.scale_y * ratio)
                }
            };
            let changed_x = set_transform_param(
                node,
                "scale_x",
                transform_pointer_target(target_x, start.scale_x, fine),
                frame,
                auto_key,
            );
            let changed_y = set_transform_param(
                node,
                "scale_y",
                transform_pointer_target(target_y, start.scale_y, fine),
                frame,
                auto_key,
            );
            drag.values.scale_x = node.f("scale_x");
            drag.values.scale_y = node.f("scale_y");
            changed_x || changed_y
        }
    }
}

fn paint_transform_overlay(
    painter: &egui::Painter,
    values: TransformGizmoValues,
    img_rect: Rect,
    pixels: Vec2,
    active: Option<TransformHandle>,
    label: Option<&str>,
) {
    let shape = transform_shape(values, img_rect, pixels);
    let center = shape.center;
    let move_stroke = Stroke::new(1.2_f32, TRANSFORM_MOVE);
    let ring_stroke = Stroke::new(1.5_f32, TRANSFORM_ROTATE);
    let scale_stroke = Stroke::new(1.0_f32, Color32::from_rgb(20, 20, 20));
    let active_stroke = Stroke::new(1.8_f32, Color32::WHITE);

    // Crosshair first, then the transformed ring. Both are dimmer than the
    // handles so labels stay readable over busy footage.
    painter.line_segment([shape.left, shape.right], move_stroke);
    painter.line_segment([shape.top, shape.bottom], move_stroke);
    for i in 0..shape.ring.len() {
        let a = shape.ring[i];
        let b = shape.ring[(i + 1) % shape.ring.len()];
        painter.line_segment([a, b], ring_stroke);
    }
    painter.line_segment(
        [
            center + Vec2::new(-TRANSFORM_CROSS_ARM, 0.0),
            center + Vec2::new(TRANSFORM_CROSS_ARM, 0.0),
        ],
        Stroke::new(1.6_f32, TRANSFORM_MOVE),
    );
    painter.line_segment(
        [
            center + Vec2::new(0.0, -TRANSFORM_CROSS_ARM),
            center + Vec2::new(0.0, TRANSFORM_CROSS_ARM),
        ],
        Stroke::new(1.6_f32, TRANSFORM_MOVE),
    );

    let square = |p: Pos2, kind: TransformHandle, color: Color32| {
        let rect = Rect::from_center_size(p, Vec2::splat(TRANSFORM_HANDLE_SIZE));
        painter.rect_filled(rect, 0.0, color);
        painter.rect_stroke(
            rect,
            0.0,
            if active == Some(kind) {
                active_stroke
            } else {
                scale_stroke
            },
        );
    };
    square(shape.right, TransformHandle::ScaleX, TRANSFORM_SCALE);
    square(shape.bottom, TransformHandle::ScaleY, TRANSFORM_SCALE);
    square(shape.left, TransformHandle::ScaleAll, TRANSFORM_SCALE);
    painter.circle_filled(shape.top, TRANSFORM_ROTATE_RADIUS, TRANSFORM_ROTATE);
    painter.circle_stroke(
        shape.top,
        TRANSFORM_ROTATE_RADIUS,
        if active == Some(TransformHandle::Rotate) {
            active_stroke
        } else {
            scale_stroke
        },
    );

    let font = egui::FontId::proportional(theme::scaled(8.0));
    painter.text(
        center + Vec2::new(9.0, -7.0),
        egui::Align2::LEFT_BOTTOM,
        "MOVE",
        font.clone(),
        TRANSFORM_MOVE,
    );
    painter.text(
        shape.top + Vec2::new(0.0, -9.0),
        egui::Align2::CENTER_BOTTOM,
        "ROTATE",
        font.clone(),
        TRANSFORM_ROTATE,
    );
    painter.text(
        shape.right + Vec2::new(9.0, 0.0),
        egui::Align2::LEFT_CENTER,
        "SCALE X",
        font.clone(),
        TRANSFORM_SCALE,
    );
    painter.text(
        shape.bottom + Vec2::new(9.0, 8.0),
        egui::Align2::LEFT_TOP,
        "SCALE Y",
        font.clone(),
        TRANSFORM_SCALE,
    );
    painter.text(
        shape.left + Vec2::new(-9.0, 0.0),
        egui::Align2::RIGHT_CENTER,
        "SCALE",
        font.clone(),
        TRANSFORM_SCALE,
    );
    if let Some(label) = label {
        painter.text(
            center + Vec2::new(9.0, 8.0),
            egui::Align2::LEFT_TOP,
            label,
            font,
            theme::TEXT_DIM,
        );
    }
}

fn catmull_2d(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    let a = u * u * u;
    let b = 3.0 * u * u * t;
    let c = 3.0 * u * t * t;
    let d = t * t * t;
    [
        a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
        a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1],
    ]
}

fn extrapolate_uv(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [2.0 * a[0] - b[0], 2.0 * a[1] - b[1]]
}

/// Virtual Catmull-Rom neighbours outside the mesh. Mirroring the edge keeps a
/// flat grid straight to the border instead of bowing its outer cell.
fn grid_mesh_point(
    points: &[[f32; 2]],
    cols: usize,
    rows: usize,
    c: i32,
    r: i32,
) -> [f32; 2] {
    let at_col = |c: i32, r: usize| -> [f32; 2] {
        if (0..cols as i32).contains(&c) {
            return points[r * cols + c as usize];
        }
        if c < 0 {
            extrapolate_uv(points[r * cols], points[r * cols + 1])
        } else {
            let last = cols - 1;
            extrapolate_uv(points[r * cols + last], points[r * cols + last - 1])
        }
    };
    if (0..rows as i32).contains(&r) {
        return at_col(c, r as usize);
    }
    if r < 0 {
        extrapolate_uv(at_col(c, 0), at_col(c, 1))
    } else {
        let last = rows - 1;
        extrapolate_uv(at_col(c, last), at_col(c, last - 1))
    }
}

fn paint_grid_overlay(
    painter: &egui::Painter,
    node: Option<&Node>,
    img_rect: Rect,
    selected: Option<usize>,
) {
    let Some(node) = node else { return };
    let cols = (node.i("columns").max(2) as usize).min(16);
    let rows = (node.i("rows").max(2) as usize).min(16);
    let points: Vec<[f32; 2]> = node
        .points("points")
        .iter()
        .map(|p| p.pos)
        .take(cols * rows)
        .collect();
    if points.len() != cols * rows {
        return;
    }
    let red = Color32::from_rgb(232, 56, 56);
    let stroke = Stroke::new(1.5_f32, red);
    let samples = 8;
    for r in 0..rows {
        for c in 0..cols - 1 {
            let p0 = grid_mesh_point(&points, cols, rows, c as i32 - 1, r as i32);
            let p1 = points[r * cols + c];
            let p2 = points[r * cols + c + 1];
            let p3 = grid_mesh_point(&points, cols, rows, c as i32 + 2, r as i32);
            let mut from = screen_pos(p1, img_rect, &EditSpaceMap::identity());
            for s in 1..=samples {
                let t = s as f32 / samples as f32;
                let local = catmull_2d(p0, p1, p2, p3, t);
                let to = screen_pos(local, img_rect, &EditSpaceMap::identity());
                painter.line_segment([from, to], stroke);
                from = to;
            }
        }
    }
    for c in 0..cols {
        for r in 0..rows - 1 {
            let p0 = grid_mesh_point(&points, cols, rows, c as i32, r as i32 - 1);
            let p1 = points[r * cols + c];
            let p2 = points[(r + 1) * cols + c];
            let p3 = grid_mesh_point(&points, cols, rows, c as i32, r as i32 + 2);
            let mut from = screen_pos(p1, img_rect, &EditSpaceMap::identity());
            for s in 1..=samples {
                let t = s as f32 / samples as f32;
                let local = catmull_2d(p0, p1, p2, p3, t);
                let to = screen_pos(local, img_rect, &EditSpaceMap::identity());
                painter.line_segment([from, to], stroke);
                from = to;
            }
        }
    }
    for (i, point) in points.iter().enumerate() {
        let pos = screen_pos(*point, img_rect, &EditSpaceMap::identity());
        painter.circle_filled(pos, 3.4, red);
        if selected == Some(i) {
            painter.circle_stroke(pos, 5.4, Stroke::new(1.0_f32, Color32::WHITE));
        }
    }
}

fn add_mask_point(node: &mut Node, p: Pos2, img_rect: Rect, map: &EditSpaceMap) -> usize {
    if node.kind == NodeKind::Roto {
        // Viewer clicks must create the vector item themselves: a fresh Roto
        // starts with an empty table, and a selected paint layer has none.
        // Clone now draws a closed selection rather than brush stamps.
        if node.e("paint_tool") == engine::roto::ITEM_CLONE {
            engine::roto::ensure_viewer_clone(node);
        } else {
            engine::roto::ensure_viewer_shape(node);
        }
    }
    let pos = roto_pointer_to_item(node, p, img_rect, map);
    // New spline points are linear corners; Z makes them smooth on demand.
    let fresh = |pos| {
        if node.e("shape") == 2 {
            MaskPoint::new(pos, 0.0)
        } else {
            MaskPoint::linear(pos, 0.0)
        }
    };
    let mut points = node.points("points");
    let open = engine::roto::active_is_open(node);
    let index;
    if node.e("shape") == 0 && points.len() >= 2 && !open {
        // Insert into the closest segment instead of always appending after
        // the last point, which drew a long chord across the whole shape.
        let mut best = (f32::INFINITY, points.len());
        for i in 0..points.len() {
            let a = screen_pos(points[i].pos, img_rect, map);
            let b = screen_pos(points[(i + 1) % points.len()].pos, img_rect, map);
            let distance = segment_distance(p, a, b);
            if distance < best.0 {
                best = (distance, i + 1);
            }
        }
        index = best.1 % points.len();
        points.insert(index, fresh(pos));
    } else if node.e("shape") == 0 || points.len() < 3 {
        points.push(fresh(pos));
        index = points.len() - 1;
    } else {
        index = 2;
        points[2].pos = pos;
    }
    node.set_points("points", points);
    if node.kind == NodeKind::Roto {
        // Keep the layered item table in step with viewer edits so switching
        // layers or saving without a render cannot lose the drawn points.
        engine::roto::commit_active(node);
    }
    index
}

/// Remove a spline point and commit the shorter outline. Rectangles and
/// ellipses are generated from their shape type, so deletion only applies to
/// editable splines. Closed curves keep at least three points; open chains
/// keep two, matching the minimum needed for a line.
fn remove_mask_point(node: &mut Node, index: usize) -> bool {
    if node.kind != NodeKind::Roto || node.e("shape") != 0 {
        return false;
    }
    let mut points = node.points("points");
    let minimum = if engine::roto::active_is_open(node) { 2 } else { 3 };
    if index >= points.len() || points.len() <= minimum {
        return false;
    }
    points.remove(index);
    node.set_points("points", points);
    engine::roto::commit_active(node);
    true
}

fn active_roto_item(node: &Node) -> Option<engine::roto::RotoShapeData> {
    if node.kind != NodeKind::Roto
        || !matches!(
            engine::roto::active_item_type(node),
            engine::roto::ITEM_SHAPE | engine::roto::ITEM_CLONE
        )
    {
        return None;
    }
    let shapes = engine::roto::decode(node);
    let index = engine::roto::active_index(node, shapes.len());
    shapes.get(index).cloned()
}

fn active_roto_shape(node: &Node) -> Option<engine::roto::RotoShapeData> {
    active_roto_item(node)
        .filter(|item| matches!(item.kind, 0 | 1 | 2) && item.closed && !item.points.is_empty())
}

/// Points as the artist sees them: the active item's Transform applied on top
/// of the stored spline. The renderer does the same before rasterising.
/// Width / height of the displayed frame. Rotation must be applied in square
/// pixel space: in raw 0..1 coordinates a 16:9 frame shears a rotating matte.
fn roto_aspect(img_rect: Rect) -> f32 {
    (img_rect.width() / img_rect.height().max(1.0)).max(0.01)
}

fn roto_overlay_points(node: &Node, aspect: f32) -> Vec<MaskPoint> {
    let points = node.points("points");
    let Some(item) = active_roto_item(node) else { return points };
    points
        .into_iter()
        .map(|p| MaskPoint {
            pos: roto_shape_transform_point(&item, p.pos, aspect),
            in_handle: roto_shape_transform_vector(&item, p.in_handle, aspect),
            out_handle: roto_shape_transform_vector(&item, p.out_handle, aspect),
            ..p
        })
        .collect()
}

fn roto_pointer_to_item(node: &Node, p: Pos2, img_rect: Rect, map: &EditSpaceMap) -> [f32; 2] {
    let node_point = normalized_pos(p, img_rect, map);
    match active_roto_item(node) {
        Some(item) => roto_shape_inverse_point(&item, node_point, roto_aspect(img_rect)),
        None => node_point,
    }
}

/// Apply an item's scale and rotation about its pivot. `aspect` converts
/// normalised x into square-pixel units so the rotation is isotropic on screen.
fn roto_shape_transform_point(
    item: &engine::roto::RotoShapeData,
    p: [f32; 2],
    aspect: f32,
) -> [f32; 2] {
    let angle = item.rotate.to_radians();
    let (cos, sin) = (angle.cos(), angle.sin());
    let scaled = [
        (p[0] - item.pivot[0]) * aspect * item.scale[0],
        (p[1] - item.pivot[1]) * item.scale[1],
    ];
    [
        item.pivot[0] + (scaled[0] * cos - scaled[1] * sin) / aspect + item.translate[0],
        item.pivot[1] + scaled[0] * sin + scaled[1] * cos + item.translate[1],
    ]
}

fn roto_shape_transform_vector(
    item: &engine::roto::RotoShapeData,
    v: [f32; 2],
    aspect: f32,
) -> [f32; 2] {
    let angle = item.rotate.to_radians();
    let (cos, sin) = (angle.cos(), angle.sin());
    let x = v[0] * aspect * item.scale[0];
    let y = v[1] * item.scale[1];
    [(x * cos - y * sin) / aspect, x * sin + y * cos]
}

fn roto_shape_inverse_point(
    item: &engine::roto::RotoShapeData,
    p: [f32; 2],
    aspect: f32,
) -> [f32; 2] {
    let d = [
        (p[0] - item.pivot[0] - item.translate[0]) * aspect,
        p[1] - item.pivot[1] - item.translate[1],
    ];
    let angle = -item.rotate.to_radians();
    let (cos, sin) = (angle.cos(), angle.sin());
    let unrotated = [d[0] * cos - d[1] * sin, d[0] * sin + d[1] * cos];
    [
        item.pivot[0] + unrotated[0] / (aspect * item.scale[0].abs().max(0.01)),
        item.pivot[1] + unrotated[1] / item.scale[1].abs().max(0.01),
    ]
}

/// A copy of the active item with its pivot on the bounding-box centre and
/// Translate compensated so nothing jumps. Painting and hit-testing both use
/// this, so the gizmo never moves between the frame it is drawn and the frame
/// it is clicked.
fn roto_gizmo_item(
    item: &engine::roto::RotoShapeData,
    aspect: f32,
) -> engine::roto::RotoShapeData {
    let mut item = item.clone();
    if item.points.is_empty() {
        return item;
    }
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for point in &item.points {
        for axis in 0..2 {
            min[axis] = min[axis].min(point.pos[axis]);
            max[axis] = max[axis].max(point.pos[axis]);
        }
    }
    if !min[0].is_finite() {
        return item;
    }
    let centred = [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5];
    let delta = [item.pivot[0] - centred[0], item.pivot[1] - centred[1]];
    if delta[0].abs() > 1e-5 || delta[1].abs() > 1e-5 {
        let shifted = roto_shape_transform_vector(&item, delta, aspect);
        item.translate[0] += delta[0] - shifted[0];
        item.translate[1] += delta[1] - shifted[1];
        item.pivot = centred;
    }
    item
}

/// Screen positions of the pivot markers drawn for every usable Roto shape.
/// These use the full effective transform, so a parented or layer-transformed
/// item shows the pivot where the renderer actually rotates it. The centre
/// gizmo deliberately stays on the bounding-box centre; the mauve dot is the
/// only indicator of the stored pivot.
fn roto_shape_pivot_positions(
    node: &Node,
    img_rect: Rect,
    map: &EditSpaceMap,
) -> Vec<(usize, Pos2)> {
    if node.kind != NodeKind::Roto {
        return Vec::new();
    }
    let shapes = engine::roto::decode(node);
    let layers = engine::roto::decode_layers(node);
    let aspect = roto_aspect(img_rect);
    shapes
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            item.visible
                && item.used
                && matches!(
                    item.item_type,
                    engine::roto::ITEM_SHAPE | engine::roto::ITEM_CLONE
                )
                && !item.points.is_empty()
        })
        .map(|(index, item)| {
            let transform = engine::roto::effective_item_transform(item, &shapes, &layers, aspect);
            (
                index,
                screen_pos(transform.apply_point(item.pivot), img_rect, map),
            )
        })
        .collect()
}

/// Small filled mauve circles marking each shape's real pivot. The active
/// item's dot is slightly larger so it stays readable against the gizmo stems.
fn paint_roto_shape_pivots(
    painter: &egui::Painter,
    node: Option<&Node>,
    img_rect: Rect,
    map: &EditSpaceMap,
) {
    let Some(node) = node else { return };
    let active = engine::roto::active_index(node, engine::roto::decode(node).len());
    let fill = Color32::from_rgb(190, 120, 210);
    let outline = Stroke::new(1.0_f32, Color32::from_rgb(38, 28, 46));
    for (index, p) in roto_shape_pivot_positions(node, img_rect, map) {
        let radius = if index == active { 4.5 } else { 3.5 };
        painter.circle_filled(p, radius, fill);
        painter.circle_stroke(p, radius + 0.4, outline);
    }
}

fn roto_shape_gizmo_geometry(
    node: &Node,
    img_rect: Rect,
    map: &EditSpaceMap,
) -> Option<(Pos2, Pos2, Pos2, Pos2)> {
    let active = active_roto_shape(node)?;
    let aspect = roto_aspect(img_rect);
    let item = roto_gizmo_item(&active, aspect);
    if item.points.is_empty() {
        return None;
    }
    // Anchor on the transformed pivot, then place all three handles in screen
    // pixels. Deriving them from normalised bounding-box corners made the
    // cross stretch and skew whenever the item rotated on a non-square frame.
    let center = screen_pos(
        roto_shape_transform_point(&item, item.pivot, aspect),
        img_rect,
        map,
    );
    let extent = item
        .points
        .iter()
        .map(|p| {
            center.distance(screen_pos(
                roto_shape_transform_point(&item, p.pos, aspect),
                img_rect,
                map,
            ))
        })
        .fold(0.0_f32, f32::max);
    let radius = (extent + 12.0).clamp(28.0, 96.0);
    Some((
        center,
        center + Vec2::new(0.0, -radius),
        center + Vec2::new(radius, 0.0),
        center + Vec2::new(0.0, radius),
    ))
}

/// Move the active item's pivot to its own bounding-box centre, compensating
/// Translate so the item does not jump. Viewer-drawn Beziers inherit the
/// default `(0.5, 0.5)` pivot even when drawn elsewhere; without this, the
/// centre gizmo would orbit a remote point instead of rotating the shape on
/// itself.
fn normalize_roto_pivot(node: &mut Node, aspect: f32) {
    let Some(original) = active_roto_item(node) else { return };
    let item = roto_gizmo_item(&original, aspect);
    if (item.pivot[0] - original.pivot[0]).abs() < 1e-5
        && (item.pivot[1] - original.pivot[1]).abs() < 1e-5
    {
        return;
    }
    let mut shapes = engine::roto::decode(node);
    let index = engine::roto::active_index(node, shapes.len());
    if let Some(shape) = shapes.get_mut(index) {
        *shape = item;
    }
    engine::roto::encode(node, &shapes);
}

fn roto_shape_drag_at(
    node: &mut Node,
    p: Pos2,
    img_rect: Rect,
    map: &EditSpaceMap,
) -> Option<RotoShapeDrag> {
    normalize_roto_pivot(node, roto_aspect(img_rect));
    let (center, rotate, scale, translate) = roto_shape_gizmo_geometry(node, img_rect, map)?;
    let kind = if p.distance(rotate) <= 11.0 {
        RotoShapeHandle::Rotate
    } else if p.distance(scale) <= 11.0 {
        RotoShapeHandle::Scale
    } else if p.distance(translate) <= 11.0 {
        RotoShapeHandle::Translate
    } else {
        return None;
    };
    let item = active_roto_shape(node)?;
    Some(RotoShapeDrag {
        kind,
        center,
        start_angle: (p.y - center.y).atan2(p.x - center.x),
        start_rotate: item.rotate,
        start_radius: p.distance(center).max(1.0),
        start_scale: item.scale,
        start_pointer: p,
        start_translate: item.translate,
    })
}

fn paint_roto_shape_gizmo(
    painter: &egui::Painter,
    node: &Node,
    img_rect: Rect,
    map: &EditSpaceMap,
) {
    let Some((center, rotate, scale, translate)) = roto_shape_gizmo_geometry(node, img_rect, map)
    else {
        return;
    };
    let stem = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(120, 190, 235, 160));
    let outline = Stroke::new(1.0_f32, Color32::from_rgb(24, 24, 24));
    painter.line_segment([center, rotate], stem);
    painter.line_segment([center, scale], stem);
    painter.line_segment([center, translate], stem);
    painter.circle_filled(rotate, 4.5, Color32::from_rgb(100, 180, 235));
    painter.circle_stroke(rotate, 5.2, outline);
    let box_rect = Rect::from_center_size(scale, Vec2::splat(9.0));
    painter.rect_filled(box_rect, 1.0, Color32::from_rgb(235, 190, 100));
    painter.rect_stroke(box_rect, 1.0, outline);
    let half = 5.0;
    let diamond = vec![
        Pos2::new(translate.x, translate.y - half),
        Pos2::new(translate.x + half, translate.y),
        Pos2::new(translate.x, translate.y + half),
        Pos2::new(translate.x - half, translate.y),
    ];
    painter.add(egui::Shape::convex_polygon(
        diamond,
        Color32::from_rgb(120, 220, 160),
        outline,
    ));
}

fn set_roto_item_transform(node: &mut Node, edit: impl FnOnce(&mut engine::roto::RotoShapeData)) {
    engine::roto::commit_active(node);
    let mut shapes = engine::roto::decode(node);
    let index = engine::roto::active_index(node, shapes.len());
    if let Some(item) = shapes.get_mut(index) {
        edit(item);
    }
    engine::roto::encode(node, &shapes);
}

fn commit_roto_shapes(node: &mut Node, frame: i32, auto_key: bool) {
    let Some(p) = node.param_mut(engine::roto::SHAPES_PARAM) else {
        return;
    };
    if !p.is_animated() && !auto_key {
        return;
    }
    let value = p.value.clone();
    let interp = p.key_interp_at(frame as f32);
    p.set_key(frame as f32, value, interp);
}

fn apply_overlay_drag(
    node: &mut Node,
    drag: OverlayDrag,
    p: Pos2,
    img_rect: Rect,
    zoom: f32,
    mirror: bool,
    selection: &[usize],
    map: &EditSpaceMap,
    roto_shape_drag: Option<RotoShapeDrag>,
) {
    let mut points = node.points("points");
    match drag {
        OverlayDrag::Point(i) => {
            let Some(grabbed) = points.get(i) else { return };
            let next = roto_pointer_to_item(node, p, img_rect, map);
            let delta = [next[0] - grabbed.pos[0], next[1] - grabbed.pos[1]];
            // Dragging one of several selected points moves the whole
            // selection; tangent and feather drags stay single-point edits.
            let targets: Vec<usize> = if selection.contains(&i) && selection.len() > 1 {
                selection
                    .iter()
                    .copied()
                    .filter(|index| *index < points.len())
                    .collect()
            } else {
                vec![i]
            };
            for index in targets {
                if let Some(point) = points.get_mut(index) {
                    point.pos[0] += delta[0];
                    point.pos[1] += delta[1];
                    if point.in_handle != [0.0, 0.0] {
                        point.in_handle[0] += delta[0];
                        point.in_handle[1] += delta[1];
                    }
                    if point.out_handle != [0.0, 0.0] {
                        point.out_handle[0] += delta[0];
                        point.out_handle[1] += delta[1];
                    }
                }
            }
        }
        OverlayDrag::InHandle(i) | OverlayDrag::OutHandle(i) => {
            if let Some(point) = points.get_mut(i) {
                let pos = roto_pointer_to_item(node, p, img_rect, map);
                let offset = [pos[0] - point.pos[0], pos[1] - point.pos[1]];
                if mirror && point.smooth {
                    point.in_handle = [-offset[0], -offset[1]];
                    point.out_handle = offset;
                } else {
                    point.smooth = false;
                    if matches!(drag, OverlayDrag::InHandle(_)) {
                        point.in_handle = offset;
                    } else {
                        point.out_handle = offset;
                    }
                }
            }
        }
        OverlayDrag::Feather(i) => {
            if engine::roto::feather_enabled(node) {
                if let Some(point) = points.get_mut(i) {
                    let shown = active_roto_item(node)
                        .map(|item| roto_shape_transform_point(&item, point.pos, roto_aspect(img_rect)))
                        .unwrap_or(point.pos);
                    let center = screen_pos(shown, img_rect, map);
                    let min_dim = img_rect.width().min(img_rect.height()).max(1.0);
                    let global = node.f("softness").max(0.0) * zoom;
                    point.falloff =
                        ((center.distance(p) - global).max(0.0) / min_dim).clamp(0.0, 0.5);
                }
            }
        }
        OverlayDrag::RotoShapeRotate => {
            let Some(drag) = roto_shape_drag else { return };
            let angle = (p.y - drag.center.y).atan2(p.x - drag.center.x);
            let mut delta = angle - drag.start_angle;
            while delta > std::f32::consts::PI {
                delta -= std::f32::consts::TAU;
            }
            while delta < -std::f32::consts::PI {
                delta += std::f32::consts::TAU;
            }
            let rotate = drag.start_rotate + delta.to_degrees();
            set_roto_item_transform(node, |item| item.rotate = rotate);
        }
        OverlayDrag::RotoShapeScale => {
            let Some(drag) = roto_shape_drag else { return };
            let factor = (p.distance(drag.center) / drag.start_radius).clamp(0.05, 20.0);
            let scale = [
                drag.start_scale[0] * factor,
                drag.start_scale[1] * factor,
            ];
            set_roto_item_transform(node, |item| item.scale = scale);
        }
        OverlayDrag::RotoShapeTranslate => {
            let Some(drag) = roto_shape_drag else { return };
            let start = [
                (drag.start_pointer.x - img_rect.left()) / img_rect.width().max(1.0),
                (drag.start_pointer.y - img_rect.top()) / img_rect.height().max(1.0),
            ];
            let current = [
                (p.x - img_rect.left()) / img_rect.width().max(1.0),
                (p.y - img_rect.top()) / img_rect.height().max(1.0),
            ];
            // Convert through the edit-space map so a Roto overlay drawn on
            // a differently sized plate still tracks the pointer exactly.
            let start_node = map.to_node(start);
            let current_node = map.to_node(current);
            let translate = [
                drag.start_translate[0] + current_node[0] - start_node[0],
                drag.start_translate[1] + current_node[1] - start_node[1],
            ];
            set_roto_item_transform(node, |item| item.translate = translate);
        }
        OverlayDrag::RampStart
        | OverlayDrag::RampEnd
        | OverlayDrag::TrackPoint(_)
        | OverlayDrag::PatternSize(_)
        | OverlayDrag::SearchSize(_)
        | OverlayDrag::CornerPin(_) => {}
    }
    node.set_points("points", points);
}

fn paint_mask_overlay(
    painter: &egui::Painter,
    node: Option<&Node>,
    img_rect: Rect,
    zoom: f32,
    selected: &[usize],
    map: &EditSpaceMap,
) {
    let Some(node) = node else { return };
    let points = roto_overlay_points(node, roto_aspect(img_rect));
    if points.is_empty() {
        return;
    }
    paint_roto_shape_gizmo(painter, node, img_rect, map);
    let shape = node.e("shape");
    let line = Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(240, 210, 80, 230));
    let dotted = Stroke::new(1.0_f32, Color32::from_rgb(135, 45, 55));
    let red = Color32::from_rgb(230, 70, 80);
    let red_stroke = Stroke::new(1.5_f32, red);
    let red_thin = Stroke::new(1.0_f32, red);
    let yellow = Color32::from_rgb(232, 190, 64);
    let yellow_stroke = Stroke::new(1.2_f32, yellow);
    let green = node
        .param("overlay_color")
        .map(|p| p.value.as_color())
        .map(|c| {
            Color32::from_rgb(
                (c[0].clamp(0.0, 1.0) * 255.0) as u8,
                (c[1].clamp(0.0, 1.0) * 255.0) as u8,
                (c[2].clamp(0.0, 1.0) * 255.0) as u8,
            )
        })
        .unwrap_or_else(|| Color32::from_rgb(90, 200, 110));
    let outline = Stroke::new(1.0_f32, Color32::from_rgb(30, 30, 30));
    let selected_stroke = Stroke::new(1.5_f32, Color32::WHITE);
    let min_dim = img_rect.width().min(img_rect.height()).max(1.0);
    let winding = mask_winding_sign(&points, img_rect, map);
    let feather_on = engine::roto::feather_enabled(node);

    if shape == 0 {
        let open_shape = node.kind == NodeKind::Roto && engine::roto::active_is_open(node);
        if open_shape {
            // While drawing, show only the chain the artist has placed. There
            // is no filled matte and no closing segment until they close it.
            let mut prev = None;
            for point in &points {
                let s = screen_pos(point.pos, img_rect, map);
                if let Some(p) = prev {
                    painter.line_segment([p, s], red_stroke);
                }
                prev = Some(s);
            }
            if points.len() >= 3 {
                let first = screen_pos(points[0].pos, img_rect, map);
                painter.circle_stroke(first, MASK_POINT_RADIUS + 5.0, yellow_stroke);
            }
        } else {
            let path = ops::mask_path(&points, 12);
            let count = path.len().saturating_sub(1).max(1);

            // Dotted burgundy line marks the outer edge of the feather. It is
            // hidden while feathering is disabled so the spline reads as hard.
            if feather_on {
                let mut prev_outer = None;
                for (i, normalized) in path.iter().enumerate() {
                    let a = screen_pos(path[(i + count - 1) % count], img_rect, map);
                    let b = screen_pos(path[(i + 1) % count], img_rect, map);
                    let normal = outward_normal(a, b, winding);
                    let pi = (i / 12).min(points.len() - 1);
                    let outer = screen_pos(*normalized, img_rect, map)
                        + normal * feather_screen_width(node, &points[pi], min_dim, zoom);
                    if i % 2 == 0 {
                        if let Some(prev) = prev_outer {
                            painter.line_segment([prev, outer], dotted);
                        }
                        prev_outer = Some(outer);
                    } else {
                        prev_outer = None;
                    }
                }
            }

            // The red curve is the opaque spline boundary.
            let mut prev = None;
            for normalized in &path {
                let s = screen_pos(*normalized, img_rect, map);
                if let Some(p) = prev {
                    painter.line_segment([p, s], red_stroke);
                }
                prev = Some(s);
            }
        }

        for i in 0..points.len() {
            let point = &points[i];
            let center = screen_pos(point.pos, img_rect, map);
            if open_shape {
                painter.circle_filled(center, MASK_POINT_RADIUS, green);
                painter.circle_stroke(center, MASK_POINT_RADIUS, outline);
                if selected.contains(&i) {
                    painter.circle_stroke(center, MASK_POINT_RADIUS + 3.0, selected_stroke);
                }
                continue;
            }
            let prev_pos = points[(i + points.len() - 1) % points.len()].pos;
            let next_pos = points[(i + 1) % points.len()].pos;
            let (in_off, out_off) = point.effective_handles(prev_pos, next_pos);
            let center = screen_pos(point.pos, img_rect, map);
            let in_offset = map.to_viewer_vector(in_off);
            let out_offset = map.to_viewer_vector(out_off);
            let in_handle = center
                + Vec2::new(in_offset[0] * img_rect.width(), in_offset[1] * img_rect.height());
            let out_handle = center
                + Vec2::new(out_offset[0] * img_rect.width(), out_offset[1] * img_rect.height());
            painter.line_segment([in_handle, center], yellow_stroke);
            painter.line_segment([center, out_handle], yellow_stroke);
            painter.circle_filled(in_handle, 3.0, yellow);
            painter.circle_filled(out_handle, 3.0, yellow);

            if feather_on {
                let normal = mask_outward_normal(&points, i, img_rect, winding, map);
                let tip = center + normal * feather_screen_width(node, point, min_dim, zoom);
                painter.line_segment([center, tip], red_thin);
                painter.circle_filled(tip, MASK_FEATHER_RADIUS, red);
            }

            painter.circle_filled(center, MASK_POINT_RADIUS, green);
            painter.circle_stroke(center, MASK_POINT_RADIUS, outline);
            if selected.contains(&i) {
                painter.circle_stroke(center, MASK_POINT_RADIUS + 3.0, selected_stroke);
            }
        }
        return;
    }

    // Rectangles and ellipses store their geometry as points too. Draw the
    // transformed path, not an axis-aligned box from two corners, so rotation
    // and non-uniform scale are visible in the overlay exactly as rendered.
    let mut prev = None;
    for normalized in ops::mask_path(&points, 12) {
        let s = screen_pos(normalized, img_rect, map);
        if let Some(p) = prev {
            painter.line_segment([p, s], line);
        }
        prev = Some(s);
    }

    for i in mask_indices(shape, points.len()) {
        let point = &points[i];
        let center = screen_pos(point.pos, img_rect, map);
        if feather_on {
            let tip = center + Vec2::new(feather_screen_width(node, point, min_dim, zoom), 0.0);
            painter.line_segment([center, tip], red_thin);
            painter.circle_filled(tip, MASK_FEATHER_RADIUS, red);
        }
        painter.circle_filled(center, MASK_POINT_RADIUS, green);
        painter.circle_stroke(center, MASK_POINT_RADIUS, outline);
        if selected.contains(&i) {
            painter.circle_stroke(center, MASK_POINT_RADIUS + 3.0, selected_stroke);
        }
    }
}

const TRACK_HANDLE_RADIUS: f32 = 7.0;

/// Where a normalised input-space position appears on screen.
///
/// A tracker node that is its own viewer target shows its *output*, which the
/// node may have warped. Drawing the overlay in input space made the boxes and
/// the motion path slide away from the feature they were tracking, which reads
/// as "the picture moves instead of the tracker". Mapping the points through
/// the same transform the renderer applied keeps them glued to the feature.
fn overlay_pos(p: [f32; 2], map: Option<&engine::TrackPointMap>, img_rect: Rect) -> Pos2 {
    screen_pos(
        map.map(|m| m.apply(p)).unwrap_or(p),
        img_rect,
        &EditSpaceMap::identity(),
    )
}

/// The inverse of [`overlay_pos`]: a screen position back in input space, so
/// dragging a point on a warped output still moves the point the user grabbed.
fn overlay_local(p: Pos2, map: Option<&engine::TrackPointMap>, img_rect: Rect) -> [f32; 2] {
    let shown = normalized_pos(p, img_rect, &EditSpaceMap::identity());
    map.and_then(|m| m.inverse())
        .map(|inv| inv.apply(shown))
        .unwrap_or(shown)
}

/// Active track centre and its pattern/search boxes in viewer pixels.
fn track_boxes(
    node: &Node,
    img_rect: Rect,
    zoom: f32,
    map: Option<&engine::TrackPointMap>,
) -> Option<(usize, Pos2, Rect, Rect)> {
    let points = node.points("points");
    if points.is_empty() {
        return None;
    }
    let active = (node.i("track").max(0) as usize).min(points.len() - 1);
    let center = overlay_pos(points[active].pos, map, img_rect);
    let px = zoom.max(0.02);
    let pattern = node.v2("pattern");
    let search = node.v2("search");
    Some((
        active,
        center,
        Rect::from_center_size(
            center,
            Vec2::new(pattern[0].max(3.0) * px, pattern[1].max(3.0) * px),
        ),
        Rect::from_center_size(
            center,
            Vec2::new(search[0].max(5.0) * px, search[1].max(5.0) * px),
        ),
    ))
}

/// Corner and edge-midpoint anchors drawn on a resizable tracker box.
fn box_handle_positions(rect: Rect) -> [Pos2; 8] {
    [
        rect.left_top(),
        rect.center_top(),
        rect.right_top(),
        Pos2::new(rect.right(), rect.center().y),
        rect.right_bottom(),
        rect.center_bottom(),
        rect.left_bottom(),
        Pos2::new(rect.left(), rect.center().y),
    ]
}

/// Texture UVs for the search window of the active track, plus its pattern and
/// search sizes in source pixels. The crop is kept inside the image even when
/// the track sits on a border, so the zoom view never samples outside it.
fn tracker_zoom_crop(
    node: &Node,
    map: Option<&engine::TrackPointMap>,
    full_size: [usize; 2],
) -> Option<(Rect, [f32; 2], [f32; 2], [f32; 2])> {
    if node.kind != NodeKind::Tracking2D {
        return None;
    }
    let points = node.points("points");
    if points.is_empty() {
        return None;
    }
    let active = (node.i("track").max(0) as usize).min(points.len() - 1);
    let point = map
        .map(|m| m.apply(points[active].pos))
        .unwrap_or(points[active].pos);
    let search = node.v2("search");
    let pattern = node.v2("pattern");
    let size = Vec2::new(
        (search[0].max(5.0) / full_size[0].max(1) as f32).min(1.0),
        (search[1].max(5.0) / full_size[1].max(1) as f32).min(1.0),
    );
    let center = Pos2::new(point[0], point[1])
        .clamp(Pos2::ZERO + size * 0.5, Pos2::new(1.0, 1.0) - size * 0.5);
    Some((
        Rect::from_center_size(center, size),
        [point[0], point[1]],
        search,
        pattern,
    ))
}

/// Fit the search window into the zoom viewport without changing its aspect,
/// and place the pattern box at the same scale inside it.
fn zoom_box_layout(
    viewport: Rect,
    crop: Rect,
    point: [f32; 2],
    search: [f32; 2],
    pattern: [f32; 2],
) -> (Rect, Rect) {
    let scale = (viewport.width() / search[0].max(1.0))
        .min(viewport.height() / search[1].max(1.0));
    let search_rect = Rect::from_center_size(
        viewport.center(),
        Vec2::new(search[0] * scale, search[1] * scale),
    );
    // The crop may have been clamped at an image border. Place the pattern
    // where the track actually lies inside it, not necessarily at its centre.
    let within = Vec2::new(
        ((point[0] - crop.min.x) / crop.width().max(1e-6)).clamp(0.0, 1.0),
        ((point[1] - crop.min.y) / crop.height().max(1e-6)).clamp(0.0, 1.0),
    );
    let center = search_rect.min + within * search_rect.size();
    let pattern_rect = Rect::from_center_size(
        center,
        Vec2::new(pattern[0].max(0.0) * scale, pattern[1].max(0.0) * scale),
    );
    (search_rect, pattern_rect)
}

/// Draw the magnified search view in the given corner of the canvas.
fn paint_tracker_zoom(
    painter: &egui::Painter,
    tex: &egui::TextureHandle,
    node: &Node,
    frame: i32,
    inset: Rect,
    crop: Rect,
    point: [f32; 2],
    search: [f32; 2],
    pattern: [f32; 2],
) {
    let active = (node.i("track").max(0) as usize).min(node.points("points").len().saturating_sub(1));
    painter.rect_filled(inset, 0.0, Color32::from_rgba_unmultiplied(20, 23, 27, 235));
    painter.rect_stroke(
        inset,
        0.0,
        Stroke::new(1.0_f32, Color32::from_rgb(95, 105, 115)),
    );
    let header = Rect::from_min_max(
        inset.min,
        Pos2::new(inset.right(), inset.top() + 16.0),
    );
    painter.rect_filled(header, 0.0, Color32::from_rgba_unmultiplied(34, 38, 44, 240));
    painter.text(
        header.min + Vec2::new(5.0, 1.0),
        egui::Align2::LEFT_TOP,
        format!("track{}", active + 1),
        egui::FontId::monospace(theme::scaled(9.0)),
        theme::TEXT_FAINT,
    );
    painter.text(
        header.max + Vec2::new(-5.0, 1.0),
        egui::Align2::RIGHT_TOP,
        format!("Frame {}", frame),
        egui::FontId::monospace(theme::scaled(9.0)),
        theme::TEXT_FAINT,
    );
    let viewport = Rect::from_min_max(
        inset.min + Vec2::new(0.0, 16.0),
        inset.max,
    );
    let (search_rect, pattern_rect) = zoom_box_layout(viewport, crop, point, search, pattern);
    painter.image(tex.id(), search_rect, crop, Color32::WHITE);
    painter.rect_stroke(
        search_rect,
        0.0,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(210, 215, 220, 220)),
    );
    painter.rect_stroke(
        pattern_rect,
        0.0,
        Stroke::new(1.2_f32, Color32::from_rgb(90, 210, 235)),
    );
    // Crosshair, matching the tracker glyph: the exact centre is what the
    // search writes to the point's key at this frame.
    let c = pattern_rect.center();
    let arm = pattern_rect.size() * 0.5 + Vec2::splat(4.0);
    painter.line_segment(
        [c - Vec2::new(arm.x, 0.0), c + Vec2::new(arm.x, 0.0)],
        Stroke::new(1.0_f32, Color32::from_rgb(20, 20, 20)),
    );
    painter.line_segment(
        [c - Vec2::new(0.0, arm.y), c + Vec2::new(0.0, arm.y)],
        Stroke::new(1.0_f32, Color32::from_rgb(20, 20, 20)),
    );
    painter.circle_filled(c, 1.6, Color32::from_rgb(240, 240, 240));
}

/// Which of the eight handles was grabbed: corners (0,2,4,6) scale both axes,
/// the mid-edge handles (1,3,5,7) move one axis only.
fn box_handle_at(rect: Rect, p: Pos2) -> Option<usize> {
    box_handle_positions(rect)
        .iter()
        .position(|h| h.distance(p) <= TRACK_HANDLE_RADIUS)
}

fn hit_track_handle(
    node: &Node,
    p: Pos2,
    img_rect: Rect,
    zoom: f32,
    map: Option<&engine::TrackPointMap>,
) -> Option<OverlayDrag> {
    for (i, point) in node.points("points").iter().enumerate() {
        if overlay_pos(point.pos, map, img_rect).distance(p) <= 8.0 {
            return Some(OverlayDrag::TrackPoint(i));
        }
    }
    if node.kind == NodeKind::Tracking2D {
        if let Some((_, _, pattern, search)) = track_boxes(node, img_rect, zoom, map) {
            if let Some(i) = box_handle_at(search, p) {
                return Some(OverlayDrag::SearchSize(i));
            }
            if let Some(i) = box_handle_at(pattern, p) {
                return Some(OverlayDrag::PatternSize(i));
            }
        }
    }
    None
}

fn add_track_point(
    node: &mut Node,
    p: Pos2,
    img_rect: Rect,
    map: Option<&engine::TrackPointMap>,
) {
    let mut points = node.points("points");
    points.push(MaskPoint::new(overlay_local(p, map, img_rect), 0.0));
    node.set_points("points", points);
}

fn apply_track_drag(
    node: &mut Node,
    drag: OverlayDrag,
    p: Pos2,
    img_rect: Rect,
    map: Option<&engine::TrackPointMap>,
) {
    let OverlayDrag::TrackPoint(i) = drag else { return };
    let local = overlay_local(p, map, img_rect);
    let mut points = node.points("points");
    if let Some(point) = points.get_mut(i) {
        point.pos = local;
    }
    node.set_points("points", points);
}

/// Resize a tracker box from one of its eight handles. Mid-edge handles change
/// just that axis, corner handles scale both axes together. Sizes are stored as
/// source-image pixels, with the search box at least 2 px wider and taller
/// than the pattern it contains.
fn apply_track_size_drag(
    node: &mut Node,
    drag: OverlayDrag,
    p: Pos2,
    img_rect: Rect,
    zoom: f32,
    map: Option<&engine::TrackPointMap>,
) -> bool {
    let Some((_, center, pattern_rect, search_rect)) = track_boxes(node, img_rect, zoom, map)
    else {
        return false;
    };
    let (handle, rect, key, min) = match drag {
        OverlayDrag::PatternSize(i) => (i, pattern_rect, "pattern", 3.0_f32),
        OverlayDrag::SearchSize(i) => (i, search_rect, "search", 5.0_f32),
        _ => return false,
    };
    if handle >= 8 {
        return false;
    }
    let current = node.v2(key);
    let base = [current[0].max(min), current[1].max(min)];
    let other = node.v2(if key == "pattern" { "search" } else { "pattern" });
    let delta = p - center;
    let mut size = base;
    if handle % 2 == 0 {
        // Corner: scale by the dominant outward movement, so dragging either
        // the horizontal or vertical direction changes both axes together.
        let sign = match handle {
            0 => [-1.0, -1.0],
            2 => [1.0, -1.0],
            4 => [1.0, 1.0],
            _ => [-1.0, 1.0],
        };
        let half = [rect.width() * 0.5, rect.height() * 0.5];
        let scale = (sign[0] * delta.x / half[0].max(0.001))
            .max(sign[1] * delta.y / half[1].max(0.001));
        let mut lower = 0.0_f32;
        let mut upper = 2000.0_f32 / base[0].max(base[1]);
        for axis in 0..2 {
            lower = lower.max(min / base[axis]);
            if key == "pattern" {
                upper = upper.min((other[axis] - 2.0).max(min) / base[axis]);
            } else {
                lower = lower.max((other[axis] + 2.0) / base[axis]);
            }
        }
        let scale = scale.clamp(lower, upper.max(lower));
        size = [base[0] * scale, base[1] * scale];
    } else {
        // Edge midpoint: only the perpendicular axis moves.
        let axis = if handle == 1 || handle == 5 { 1 } else { 0 };
        let delta_px = if axis == 0 { delta.x } else { delta.y };
        size[axis] = (delta_px.abs() * 2.0 / zoom.max(0.02)).round();
    }
    for axis in 0..2 {
        size[axis] = if key == "pattern" {
            size[axis].min(other[axis] - 2.0)
        } else {
            size[axis].max(other[axis] + 2.0)
        }
        .round()
        .clamp(min, 2000.0);
    }
    set_size_param(node, key, size)
}

fn quad_screen_pos(quad: &[Pos2; 4], u: f32, v: f32) -> Pos2 {
    let top = quad[0].lerp(quad[1], u);
    let bottom = quad[3].lerp(quad[2], u);
    top.lerp(bottom, v)
}

fn paint_box_handles(painter: &egui::Painter, rect: Rect, fill: Color32) {
    for (i, h) in box_handle_positions(rect).into_iter().enumerate() {
        // Corners are drawn larger: they scale both axes, while the smaller
        // mid-edge squares change only the axis they sit on.
        let side = if i % 2 == 0 { 6.0 } else { 4.0 };
        let r = Rect::from_center_size(h, Vec2::splat(side));
        painter.rect_filled(r, 0.0, fill);
        painter.rect_stroke(
            r,
            0.0,
            Stroke::new(1.0_f32, Color32::from_rgb(24, 24, 24)),
        );
    }
}

/// Catmull-Rom samples through the keyed track positions. Each key remains a
/// visible dot, while the connecting spline makes the motion path readable.
fn spline_samples(points: &[Pos2], steps_per_segment: usize) -> Vec<Pos2> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let steps = steps_per_segment.max(2);
    let mut out = Vec::with_capacity((points.len() - 1) * steps + 1);
    for i in 0..points.len() - 1 {
        let p0 = points[i.saturating_sub(1)];
        let p1 = points[i];
        let p2 = points[i + 1];
        let p3 = points[(i + 2).min(points.len() - 1)];
        for step in 0..steps {
            let t = step as f32 / steps as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * (2.0 * p1.x
                    + (-p0.x + p2.x) * t
                    + (2.0 * p0.x - 5.0 * p1.x + 4.0 * p2.x - p3.x) * t2
                    + (-p0.x + 3.0 * p1.x - 3.0 * p2.x + p3.x) * t3);
            let y = 0.5
                * (2.0 * p1.y
                    + (-p0.y + p2.y) * t
                    + (2.0 * p0.y - 5.0 * p1.y + 4.0 * p2.y - p3.y) * t2
                    + (-p0.y + 3.0 * p1.y - 3.0 * p2.y + p3.y) * t3);
            out.push(Pos2::new(x, y));
        }
    }
    out.push(*points.last().unwrap());
    out
}

fn paint_track_overlay(
    painter: &egui::Painter,
    node: Option<&Node>,
    img_rect: Rect,
    zoom: f32,
    frame: i32,
    map: Option<&engine::TrackPointMap>,
) {
    let Some(node) = node else { return };
    let points = node.points("points");
    if points.is_empty() {
        return;
    }
    let screen: Vec<Pos2> = points
        .iter()
        .map(|p| overlay_pos(p.pos, map, img_rect))
        .collect();
    let outline = Stroke::new(1.0_f32, Color32::from_rgb(24, 24, 24));
    let dim = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(110, 190, 220, 150));
    let bright = Stroke::new(1.8_f32, Color32::from_rgb(90, 210, 235));
    let green = Color32::from_rgb(100, 225, 130);
    let active_color = Color32::from_rgb(245, 200, 70);

    // The unified camera tracker shows only coloured dots: relevance is
    // green/yellow/red, matching Fusion's tracker display, with no pattern
    // boxes or search handles to clutter the plate.
    if node.kind == NodeKind::CameraTracker3D {
        for (point, center) in points.iter().zip(screen.iter()) {
            let confidence = point.track_confidence.clamp(0.0, 1.0);
            let colour = if confidence >= 0.72 {
                Color32::from_rgb(92, 226, 140)
            } else if confidence >= 0.4 {
                Color32::from_rgb(245, 200, 70)
            } else {
                Color32::from_rgb(244, 92, 92)
            };
            painter.circle_filled(*center, 3.4, colour);
            painter.circle_stroke(*center, 3.4, outline);
        }
        return;
    }

    if node.kind == NodeKind::PlanarTracker && screen.len() >= 4 {
        let quad = [screen[0], screen[1], screen[2], screen[3]];
        for i in 0..4 {
            painter.line_segment([quad[i], quad[(i + 1) % 4]], bright);
        }
        for i in 1..4 {
            let t = i as f32 / 4.0;
            painter.line_segment([quad_screen_pos(&quad, t, 0.0), quad_screen_pos(&quad, t, 1.0)], dim);
            painter.line_segment([quad_screen_pos(&quad, 0.0, t), quad_screen_pos(&quad, 1.0, t)], dim);
        }
        let labels = ["TL", "TR", "BR", "BL"];
        for (i, center) in quad.iter().enumerate() {
            painter.circle_filled(*center, 5.0, if i == 0 { active_color } else { green });
            painter.circle_stroke(*center, 5.0, outline);
            painter.text(
                *center + Vec2::new(8.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                labels[i],
                egui::FontId::proportional(theme::scaled(9.0)),
                Color32::from_rgb(225, 235, 240),
            );
        }
        return;
    }

    let active = (node.i("track").max(0) as usize).min(screen.len() - 1);

    // Spline through the actual keyed positions of the active track. Every
    // keyed frame remains visible as a dot on the curve.
    if let Some(param) = node.param("points") {
        let path: Vec<Pos2> = param
            .keys
            .iter()
            .filter_map(|key| match &key.value {
                Value::Points(pts) => pts.get(active).map(|p| overlay_pos(p.pos, map, img_rect)),
                _ => None,
            })
            .collect();
        let spline = spline_samples(&path, 10);
        for pair in spline.windows(2) {
            painter.line_segment(
                [pair[0], pair[1]],
                Stroke::new(1.3_f32, Color32::from_rgba_unmultiplied(110, 190, 220, 210)),
            );
        }
        for (i, p) in path.iter().enumerate() {
            painter.circle_filled(
                *p,
                if i == 0 || i + 1 == path.len() { 2.8 } else { 2.1 },
                Color32::from_rgb(135, 210, 230),
            );
            painter.circle_stroke(*p, 2.8, outline);
        }
    }

    let px = zoom.max(0.02);
    let pattern = node.v2("pattern");
    let search = node.v2("search");
    let pattern_size = Vec2::new(pattern[0].max(3.0) * px, pattern[1].max(3.0) * px);
    let search_size = Vec2::new(search[0].max(5.0) * px, search[1].max(5.0) * px);
    for (i, center) in screen.iter().enumerate() {
        let is_active = i == active;
        if is_active {
            let search_rect = Rect::from_center_size(*center, search_size);
            painter.rect_stroke(
                search_rect,
                0.0,
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(150, 160, 170, 190)),
            );
            paint_box_handles(painter, search_rect, Color32::from_rgb(150, 160, 170));
            let pattern_rect = Rect::from_center_size(*center, pattern_size);
            painter.rect_stroke(pattern_rect, 0.0, bright);
            paint_box_handles(painter, pattern_rect, Color32::from_rgb(90, 210, 235));
            painter.line_segment(
                [
                    *center + Vec2::new(-pattern_size.x * 0.5 - 12.0, 0.0),
                    *center + Vec2::new(pattern_size.x * 0.5 + 12.0, 0.0),
                ],
                dim,
            );
            painter.line_segment(
                [
                    *center + Vec2::new(0.0, -pattern_size.y * 0.5 - 12.0),
                    *center + Vec2::new(0.0, pattern_size.y * 0.5 + 12.0),
                ],
                dim,
            );
            painter.rect_filled(
                Rect::from_min_size(
                    pattern_rect.min + Vec2::new(0.0, -16.0),
                    Vec2::new(62.0, 14.0),
                ),
                0.0,
                Color32::from_rgba_unmultiplied(30, 30, 30, 190),
            );
            painter.text(
                pattern_rect.min + Vec2::new(4.0, -15.0),
                egui::Align2::LEFT_TOP,
                format!("track{}", i + 1),
                egui::FontId::proportional(theme::scaled(9.0)),
                Color32::from_rgb(235, 235, 235),
            );
        }
        painter.circle_filled(*center, if is_active { 5.0 } else { 3.5 }, if is_active { active_color } else { green });
        painter.circle_stroke(*center, if is_active { 5.0 } else { 3.5 }, outline);
        if is_active {
            painter.text(
                *center + Vec2::new(pattern_size.x * 0.5 + 5.0, -6.0),
                egui::Align2::LEFT_BOTTOM,
                format!("Frame {}", frame),
                egui::FontId::proportional(theme::scaled(9.0)),
                active_color,
            );
        }
    }
}

/// Pixel crop limits mapped into viewer space. Crop stores its rectangle in
/// source pixels, so the guide has to use the full input size rather than the
/// displayed texture (which may be a proxy).
fn crop_keep_rect(node: &Node, img_rect: Rect, full_size: [usize; 2]) -> Rect {
    let w = full_size[0].max(1) as f32;
    let h = full_size[1].max(1) as f32;
    // `right`/`bottom` are inset widths from the far edge, not absolute
    // coordinates. The renderer subtracts them from the source size.
    let left = node.f("left").clamp(0.0, w);
    let top = node.f("top").clamp(0.0, h);
    let right = (w - node.f("right").clamp(0.0, w)).max(0.0);
    let bottom = (h - node.f("bottom").clamp(0.0, h)).max(0.0);
    let x0 = left.min(right);
    let x1 = left.max(right).max((x0 + 1.0).min(w));
    let y0 = top.min(bottom);
    let y1 = top.max(bottom).max((y0 + 1.0).min(h));
    Rect::from_min_max(
        Pos2::new(
            img_rect.left() + x0 / w * img_rect.width(),
            img_rect.top() + y0 / h * img_rect.height(),
        ),
        Pos2::new(
            img_rect.left() + x1 / w * img_rect.width(),
            img_rect.top() + y1 / h * img_rect.height(),
        ),
    )
}

fn paint_crop_overlay(
    painter: &egui::Painter,
    node: &Node,
    img_rect: Rect,
    full_size: [usize; 2],
) {
    let keep = crop_keep_rect(node, img_rect, full_size);
    if !img_rect.is_positive() || !keep.is_positive() {
        return;
    }
    let shade = Color32::from_rgba_unmultiplied(165, 165, 165, 68);
    let bands = [
        Rect::from_min_max(
            img_rect.min,
            Pos2::new(img_rect.max.x, keep.min.y.min(img_rect.max.y)),
        ),
        Rect::from_min_max(
            Pos2::new(img_rect.min.x, keep.max.y.max(img_rect.min.y)),
            img_rect.max,
        ),
        Rect::from_min_max(
            Pos2::new(img_rect.min.x, keep.min.y),
            Pos2::new(keep.min.x, keep.max.y),
        ),
        Rect::from_min_max(
            Pos2::new(keep.max.x, keep.min.y),
            Pos2::new(img_rect.max.x, keep.max.y),
        ),
    ];
    for band in bands {
        if band.is_positive() {
            painter.rect_filled(band, 0.0, shade);
        }
    }
    painter.rect_stroke(
        keep,
        0.0,
        Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(210, 210, 210, 230)),
    );
}

fn corner_pin_screen_corners(values: &CornerPinGizmoValues, img_rect: Rect) -> [Pos2; 4] {
    let mut corners = [Pos2::ZERO; 4];
    for (slot, corner) in values.corners.iter().enumerate() {
        corners[slot] = screen_pos(*corner, img_rect, &EditSpaceMap::identity());
    }
    corners
}

fn hit_corner_pin_handle(
    values: &CornerPinGizmoValues,
    p: Pos2,
    img_rect: Rect,
) -> Option<OverlayDrag> {
    let corners = corner_pin_screen_corners(values, img_rect);
    let mut best: Option<(f32, usize)> = None;
    for (i, corner) in corners.iter().enumerate() {
        let distance = corner.distance(p);
        if distance <= CORNER_PIN_HANDLE_HIT
            && best.map_or(true, |(nearest, _)| distance < nearest)
        {
            best = Some((distance, i));
        }
    }
    best.map(|(_, i)| OverlayDrag::CornerPin(i))
}

fn apply_corner_pin_drag(
    node: &mut Node,
    index: usize,
    p: Pos2,
    img_rect: Rect,
    frame: i32,
    auto_key: bool,
) -> bool {
    let Some(key) = CORNER_PIN_KEYS.get(index) else {
        return false;
    };
    let pos = normalized_pos(p, img_rect, &EditSpaceMap::identity());
    let Some(param) = node.param_mut(key) else {
        return false;
    };
    let before = param.value.clone();
    param.value = Value::Vec2(pos);
    let value_changed = before != param.value;
    let key_changed = auto_key_edit(param, frame, auto_key, &before);
    value_changed || key_changed
}

/// Four-point Corner Pin overlay. The planar tracker draws a grid to show a
/// tracked plane; Corner Pin only needs its deformed quadrilateral, so no
/// internal lines are painted here.
fn paint_corner_pin_overlay(
    painter: &egui::Painter,
    values: Option<CornerPinGizmoValues>,
    img_rect: Rect,
    active: Option<usize>,
) {
    let Some(values) = values else { return };
    let corners = corner_pin_screen_corners(&values, img_rect);
    let outline = Stroke::new(2.2_f32, Color32::from_rgb(18, 18, 18));
    let line = Stroke::new(1.2_f32, Color32::from_rgb(245, 200, 70));
    for i in 0..4 {
        let segment = [corners[i], corners[(i + 1) % 4]];
        painter.line_segment(segment, outline);
    }
    for i in 0..4 {
        let segment = [corners[i], corners[(i + 1) % 4]];
        painter.line_segment(segment, line);
    }
    for (i, corner) in corners.iter().enumerate() {
        let is_active = active == Some(i);
        let radius = if is_active {
            CORNER_PIN_HANDLE_RADIUS + 1.5
        } else {
            CORNER_PIN_HANDLE_RADIUS
        };
        painter.circle_filled(
            *corner,
            radius,
            if is_active {
                Color32::from_rgb(245, 200, 70)
            } else {
                Color32::from_rgb(96, 208, 232)
            },
        );
        painter.circle_stroke(*corner, radius, outline);
        painter.text(
            *corner + Vec2::new(8.0, -8.0),
            egui::Align2::LEFT_BOTTOM,
            CORNER_PIN_LABELS[i],
            egui::FontId::proportional(theme::scaled(9.0)),
            Color32::from_rgb(235, 235, 235),
        );
    }
}

fn hit_ramp_handle(node: &Node, p: Pos2, img_rect: Rect) -> Option<OverlayDrag> {
    let start = screen_pos(node.v2("start"), img_rect, &EditSpaceMap::identity());
    let end = screen_pos(node.v2("end"), img_rect, &EditSpaceMap::identity());
    if start.distance(p) <= 8.0 {
        Some(OverlayDrag::RampStart)
    } else if end.distance(p) <= 8.0 {
        Some(OverlayDrag::RampEnd)
    } else {
        None
    }
}

fn apply_ramp_drag(node: &mut Node, drag: OverlayDrag, p: Pos2, img_rect: Rect) {
    let pos = normalized_pos(p, img_rect, &EditSpaceMap::identity());
    match drag {
        OverlayDrag::RampStart => node.set_vec2("start", pos),
        OverlayDrag::RampEnd => node.set_vec2("end", pos),
        _ => {}
    }
}

fn paint_ramp_overlay(painter: &egui::Painter, node: Option<&Node>, img_rect: Rect) {
    let Some(node) = node else { return };
    let start = screen_pos(node.v2("start"), img_rect, &EditSpaceMap::identity());
    let end = screen_pos(node.v2("end"), img_rect, &EditSpaceMap::identity());
    let line = Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(240, 210, 80, 230));
    painter.line_segment([start, end], line);
    for (handle, color) in [
        (start, theme::PORT_OUTPUT),
        (end, theme::PORT_MASK),
    ] {
        painter.circle_filled(handle, 6.0, color);
        painter.circle_stroke(handle, 6.0, Stroke::new(1.0_f32, Color32::from_rgb(30, 30, 30)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NodeKind;

    #[test]
    fn viewer_channel_names_distinguish_rgb_from_rgba() {
        let mut st = ViewerState::default();
        assert_eq!(st.channel, engine::DISPLAY_CHANNEL_RGBA);
        assert_eq!(st.channel_name(), "RGBA");

        for &(channel, name) in VIEWER_CHANNELS {
            st.channel = channel;
            assert_eq!(st.channel_name(), name);
        }
    }

    #[test]
    fn corner_pin_gizmo_hits_only_the_destination_corners() {
        let values = CornerPinGizmoValues {
            corners: [
                [0.1, 0.2],
                [0.8, 0.15],
                [0.9, 0.85],
                [0.05, 0.75],
            ],
        };
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        for i in 0..4 {
            let p = screen_pos(values.corners[i], img_rect, &EditSpaceMap::identity());
            assert_eq!(
                hit_corner_pin_handle(&values, p, img_rect),
                Some(OverlayDrag::CornerPin(i)),
                "corner {i} was not grabbable"
            );
        }
        assert_eq!(
            hit_corner_pin_handle(&values, Pos2::new(100.0, 50.0), img_rect),
            None,
            "the middle of the quad must not grab a corner"
        );
    }

    #[test]
    fn corner_pin_drag_writes_and_keys_the_grabbed_corner() {
        let mut node = Node::new(1, NodeKind::CornerPin, "CornerPin1".into(), [0.0, 0.0]);
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        let target = screen_pos([0.7, 0.8], img_rect, &EditSpaceMap::identity());
        assert!(apply_corner_pin_drag(&mut node, 2, target, img_rect, 12, true));
        let br = node.v2("br");
        assert!((br[0] - 0.7).abs() < 1e-5 && (br[1] - 0.8).abs() < 1e-5);
        assert!(node.param("br").unwrap().key_at(12.0).is_some());
        assert_eq!(node.v2("tl"), [0.0, 0.0]);
    }

    #[test]
    fn crop_guide_maps_pixel_limits_into_viewer_space() {
        let mut node = Node::new(1, NodeKind::Crop, "Crop1".into(), [0.0, 0.0]);
        node.set_f("left", 20.0);
        node.set_f("top", 10.0);
        node.set_f("right", 40.0);
        node.set_f("bottom", 30.0);
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        let keep = crop_keep_rect(&node, img_rect, [200, 100]);
        assert!((keep.min.x - 20.0).abs() < 1e-5);
        assert!((keep.min.y - 10.0).abs() < 1e-5);
        assert!((keep.max.x - 160.0).abs() < 1e-5);
        assert!((keep.max.y - 70.0).abs() < 1e-5);
    }

    #[test]
    fn crop_guide_expires_after_the_edits_stop() {
        let mut st = ViewerState::default();
        let now = Instant::now();
        st.arm_crop_overlay_at(7, now);
        assert!(st.crop_overlay_active(7, now + CROP_OVERLAY_HOLD / 2));
        assert!(!st.crop_overlay_active(8, now + CROP_OVERLAY_HOLD / 2));
        assert!(!st.crop_overlay_active(7, now + CROP_OVERLAY_HOLD + Duration::from_millis(1)));

        st.arm_crop_overlay_at(7, now + CROP_OVERLAY_HOLD / 2);
        assert!(st.crop_overlay_active(
            7,
            now + CROP_OVERLAY_HOLD / 2 + CROP_OVERLAY_HOLD / 2
        ));
    }

    #[test]
    fn edge_snap_respects_the_knob_and_the_plate() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        node.set_f("brush_size", 32.0);
        let mut img = Image::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                let v = if x >= 32 { 1.0 } else { 0.0 };
                img.px[y * 64 + x] = [v, v, v, 1.0];
            }
        }
        let freehand = snapped_paint_position(&node, Some(&img), [0.42, 0.5]);
        assert_eq!(freehand, [0.42, 0.5], "0 must stay freehand");

        node.set_f("edge_snap", 1.0);
        let snapped = snapped_paint_position(&node, Some(&img), [0.42, 0.5]);
        assert!((snapped[0] - 0.5).abs() <= 2.0 / 64.0, "{snapped:?}");
        assert_eq!(
            snapped_paint_position(&node, None, [0.42, 0.5]),
            [0.42, 0.5],
            "no plate means no edge"
        );

        node.set_f("edge_snap", 0.5);
        let halfway = snapped_paint_position(&node, Some(&img), [0.42, 0.5]);
        assert!(
            halfway[0] > freehand[0] && halfway[0] < snapped[0],
            "strength blends pointer and edge"
        );
    }

    #[test]
    fn mirror_image_rect_always_fits_the_control_canvas() {
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        let wide = mirror_image_rect(canvas, [1920, 1080]);
        assert!(wide.width() <= canvas.width());
        assert!(wide.height() <= canvas.height());
        assert_eq!(wide.center(), canvas.center());

        let tall = mirror_image_rect(canvas, [100, 1000]);
        assert!(tall.width() <= canvas.width());
        assert!(tall.height() <= canvas.height());
        assert!((tall.width() / tall.height() - 0.1).abs() < 1e-5);

        // A degenerate size must never produce an infinite or NaN rectangle.
        let empty = mirror_image_rect(canvas, [0, 0]);
        assert!(empty.is_positive());
        assert!(empty.width() <= canvas.width());
    }

    #[test]
    fn colour_picker_returns_straight_rgb_for_premultiplied_pixels() {
        let img = Image::filled(1, 1, [0.25, 0.5, 0.75, 0.5]);
        let picked = sample_color(&img, 0, 0);
        assert_eq!(picked, [0.5, 1.0, 1.5, 0.5]);
        let transparent = Image::filled(1, 1, [0.1, 0.2, 0.3, 0.0]);
        assert_eq!(sample_color(&transparent, 0, 0), [0.1, 0.2, 0.3, 0.0]);
    }

    #[test]
    fn colour_picker_region_maps_display_band_to_proxy_pixels() {
        // The viewer lays out full_size * zoom; a half-scale proxy has the
        // same screen rect but twice as many logical pixels as texture pixels.
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(4.0, 2.0));
        let band = Rect::from_min_max(Pos2::new(1.0, 0.0), Pos2::new(3.0, 2.0));
        assert_eq!(
            color_pick_bounds(band, img_rect, 1.0, [4, 2], [2, 1]),
            Some(([0, 0], [2, 1]))
        );
        // A zero-size or off-image band cannot sample anything.
        assert_eq!(
            color_pick_bounds(Rect::NOTHING, img_rect, 1.0, [4, 2], [2, 1]),
            None
        );
        assert_eq!(
            color_pick_bounds(
                Rect::from_min_size(Pos2::new(500.0, 500.0), Vec2::new(10.0, 10.0)),
                img_rect,
                1.0,
                [4, 2],
                [2, 1]
            ),
            None
        );
    }

    #[test]
    fn colour_picker_region_averages_straight_pixels() {
        let mut img = Image::new(2, 1);
        img.px[0] = [0.2, 0.4, 0.0, 0.5];
        img.px[1] = [0.6, 0.8, 0.0, 0.5];
        let avg = average_color_region(&img, [0, 0], [2, 1]);
        assert!((avg[0] - 0.8).abs() < 1e-6, "red = {}", avg[0]);
        assert!((avg[1] - 1.2).abs() < 1e-6, "green = {}", avg[1]);
        assert_eq!(avg[2], 0.0);
        assert_eq!(avg[3], 0.5);
    }

    #[test]
    fn format_caption_sits_above_the_upper_right_corner() {
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let image = Rect::from_min_size(Pos2::new(50.0, 60.0), Vec2::new(200.0, 100.0));
        let pos = format_label_pos(image, canvas);
        assert!((pos.x - image.right()).abs() < 1e-6);
        assert!((pos.y - (image.top() - 4.0)).abs() < 1e-6);
        assert_eq!(format_label(1920, 1080), "1920 × 1080");
    }

    #[test]
    fn format_caption_stays_inside_the_canvas_when_the_image_is_panned_out() {
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let image = Rect::from_min_size(Pos2::new(380.0, -10.0), Vec2::new(200.0, 100.0));
        let pos = format_label_pos(image, canvas);
        assert!(pos.x <= canvas.right() - 4.0);
        assert!(pos.y >= canvas.top() + 12.0);
    }

    #[test]
    fn mask_point_edits_can_create_and_follow_keys() {
        let mut node = Node::new(1, NodeKind::Roto, "Mask".into(), [0.0, 0.0]);
        node.set_points("points", vec![MaskPoint::new([0.2, 0.2], 0.0)]);
        commit_mask_points(&mut node, 10, false);
        assert!(!node.param("points").unwrap().is_animated());

        commit_mask_points(&mut node, 10, true);
        assert_eq!(node.param("points").unwrap().keys.len(), 1);

        node.set_points("points", vec![MaskPoint::new([0.8, 0.2], 0.0)]);
        commit_mask_points(&mut node, 20, false);
        assert_eq!(node.param("points").unwrap().keys.len(), 2);

        sync_mask_to_frame(&mut node, 10);
        assert!((node.points("points")[0].pos[0] - 0.2).abs() < 1e-6);
        sync_mask_to_frame(&mut node, 20);
        assert!((node.points("points")[0].pos[0] - 0.8).abs() < 1e-6);
    }

    #[test]
    fn mask_points_are_small_but_generous_to_grab() {
        let mut node = Node::new(1, NodeKind::Roto, "Mask".into(), [0.0, 0.0]);
        node.set_points(
            "points",
            vec![
                MaskPoint::new([0.25, 0.25], 0.0),
                MaskPoint::new([0.75, 0.25], 0.0),
                MaskPoint::new([0.75, 0.75], 0.0),
                MaskPoint::new([0.25, 0.75], 0.0),
            ],
        );
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let near = screen_pos([0.25, 0.25], img_rect, &EditSpaceMap::identity()) + Vec2::new(9.0, 0.0);
        assert_eq!(
            hit_mask_handle(&node, near, img_rect, 1.0, &EditSpaceMap::identity()),
            Some(OverlayDrag::Point(0))
        );
        assert!(MASK_POINT_RADIUS > MASK_FEATHER_RADIUS);
        assert!(MASK_POINT_RADIUS < MASK_FEATHER_RADIUS * 1.5);
    }

    #[test]
    fn feather_handle_is_hidden_until_the_feature_is_enabled() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        node.param_mut("shape").unwrap().value = Value::Enum(1);
        node.set_f("softness", 20.0);
        node.set_points(
            "points",
            vec![
                MaskPoint::linear([0.25, 0.25], 0.0),
                MaskPoint::linear([0.75, 0.75], 0.0),
            ],
        );
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let tip = screen_pos([0.25, 0.25], img_rect, &EditSpaceMap::identity()) + Vec2::new(20.0, 0.0);

        assert_ne!(
            hit_mask_handle(&node, tip, img_rect, 1.0, &EditSpaceMap::identity()),
            Some(OverlayDrag::Feather(0))
        );
        engine::roto::set_feather_enabled(&mut node, true);
        assert_eq!(
            hit_mask_handle(&node, tip, img_rect, 1.0, &EditSpaceMap::identity()),
            Some(OverlayDrag::Feather(0))
        );
    }

    #[test]
    fn clone_tool_draws_a_closed_selection() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        node.param_mut("paint_tool").unwrap().value =
            Value::Enum(engine::roto::ITEM_CLONE);
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        for p in [[10.0, 10.0], [90.0, 10.0], [90.0, 90.0]] {
            add_mask_point(&mut node, Pos2::new(p[0], p[1]), img_rect, &EditSpaceMap::identity());
        }
        assert_eq!(
            engine::roto::active_item_type(&node),
            engine::roto::ITEM_CLONE
        );
        assert_eq!(node.points("points").len(), 3);
        assert!(engine::roto::active_is_open(&node));
        assert!(roto_close_click(
            &node,
            Pos2::new(10.0, 10.0),
            img_rect,
            1.0,
            &EditSpaceMap::identity()
        ));
        assert!(engine::roto::close_active(&mut node));
        assert!(!engine::roto::active_is_open(&node));
    }

    #[test]
    fn adding_a_mask_point_inserts_into_the_nearest_segment() {
        let mut node = Node::new(1, NodeKind::Roto, "Mask".into(), [0.0, 0.0]);
        node.set_points(
            "points",
            vec![
                MaskPoint::new([0.2, 0.2], 0.0),
                MaskPoint::new([0.8, 0.2], 0.0),
                MaskPoint::new([0.8, 0.8], 0.0),
                MaskPoint::new([0.2, 0.8], 0.0),
            ],
        );
        // This test exercises an already closed spline. Viewer-drawn splines
        // stay open until the artist clicks the first point again.
        engine::roto::ensure_viewer_shape(&mut node);
        assert!(engine::roto::close_active(&mut node));
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        // The right edge is between points 1 and 2, not after the last point.
        let index = add_mask_point(&mut node, screen_pos([0.8, 0.5], img_rect, &EditSpaceMap::identity()), img_rect, &EditSpaceMap::identity());
        let points = node.points("points");
        assert_eq!(index, 2, "the inserted point must be selectable for C/Z");
        assert_eq!(points.len(), 5);
        assert!((points[2].pos[0] - 0.8).abs() < 1e-6);
        assert!((points[2].pos[1] - 0.5).abs() < 1e-6);
        assert!((points[1].pos[1] - 0.2).abs() < 1e-6);
        assert!(!points[2].smooth, "new spline points start as linear corners");
    }

    #[test]
    fn overlay_points_follow_the_active_item_transform() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        engine::roto::add_shape(&mut node, 1, "Rectangle");
        let raw = node.points("points");
        let mut shapes = engine::roto::decode(&node);
        shapes[0].rotate = 90.0;
        shapes[0].scale = [2.0, 2.0];
        engine::roto::encode(&mut node, &shapes);

        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0));
        let shown = roto_overlay_points(&node, roto_aspect(img_rect));
        assert_eq!(shown.len(), raw.len());
        assert!(
            shown.iter().zip(raw.iter()).any(|(a, b)| {
                (a.pos[0] - b.pos[0]).abs() > 0.05 || (a.pos[1] - b.pos[1]).abs() > 0.05
            }),
            "overlay must show the transformed outline, not the raw points"
        );
    }

    #[test]
    fn closed_bezier_gets_the_centre_gizmo() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        engine::roto::add_shape(&mut node, 0, "Bezier");
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let geometry = roto_shape_gizmo_geometry(&node, img_rect, &EditSpaceMap::identity());
        assert!(geometry.is_some(), "closed Bezier should show rotate/scale handles");

        engine::roto::close_active(&mut node);
        let mut shapes = engine::roto::decode(&node);
        shapes[0].closed = false;
        engine::roto::encode(&mut node, &shapes);
        assert!(
            roto_shape_gizmo_geometry(&node, img_rect, &EditSpaceMap::identity()).is_none(),
            "an open Bezier being drawn should not show the gizmo"
        );
    }

    #[test]
    fn gizmo_moves_the_pivot_to_the_shape_centre_without_jumping() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        engine::roto::add_shape(&mut node, 0, "Bezier");
        node.set_points(
            "points",
            vec![
                MaskPoint::linear([0.70, 0.20], 0.0),
                MaskPoint::linear([0.90, 0.20], 0.0),
                MaskPoint::linear([0.90, 0.60], 0.0),
                MaskPoint::linear([0.70, 0.60], 0.0),
            ],
        );
        engine::roto::commit_active(&mut node);
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let map = EditSpaceMap::identity();
        let before = roto_overlay_points(&node, roto_aspect(img_rect));
        let (_, rotate, _, _) = roto_shape_gizmo_geometry(&node, img_rect, &map).unwrap();
        let _ = roto_shape_drag_at(&mut node, rotate, img_rect, &map).unwrap();

        let shapes = engine::roto::decode(&node);
        assert!((shapes[0].pivot[0] - 0.80).abs() < 1e-4);
        assert!((shapes[0].pivot[1] - 0.40).abs() < 1e-4);
        let after = roto_overlay_points(&node, roto_aspect(img_rect));
        for (a, b) in after.iter().zip(before.iter()) {
            assert!((a.pos[0] - b.pos[0]).abs() < 1e-4);
            assert!((a.pos[1] - b.pos[1]).abs() < 1e-4);
        }
    }

    #[test]
    fn rectangle_gizmo_rotates_and_scales_from_the_shape_centre() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        engine::roto::add_shape(&mut node, 1, "Rectangle");
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let map = EditSpaceMap::identity();
        let (center, rotate, _, _) = roto_shape_gizmo_geometry(&node, img_rect, &map).unwrap();

        let drag = roto_shape_drag_at(&mut node, rotate, img_rect, &map).unwrap();
        assert_eq!(drag.kind, RotoShapeHandle::Rotate);
        apply_overlay_drag(
            &mut node,
            OverlayDrag::RotoShapeRotate,
            center + Vec2::new(20.0, 0.0),
            img_rect,
            1.0,
            false,
            &[],
            &map,
            Some(drag),
        );
        let shapes = engine::roto::decode(&node);
        assert!((shapes[0].rotate - 90.0).abs() < 1.0, "rotate handle turns the item");

        let (_, _, scale, _) = roto_shape_gizmo_geometry(&node, img_rect, &map).unwrap();
        let drag = roto_shape_drag_at(&mut node, scale, img_rect, &map).unwrap();
        assert_eq!(drag.kind, RotoShapeHandle::Scale);
        let (center, _, _, _) = roto_shape_gizmo_geometry(&node, img_rect, &map).unwrap();
        apply_overlay_drag(
            &mut node,
            OverlayDrag::RotoShapeScale,
            center + (scale - center) * 1.5,
            img_rect,
            1.0,
            false,
            &[],
            &map,
            Some(drag),
        );
        let shapes = engine::roto::decode(&node);
        assert!(shapes[0].scale[0] > 1.3, "scale handle grows the item");
    }

    #[test]
    fn rectangle_gizmo_translates_the_whole_shape() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        engine::roto::add_shape(&mut node, 1, "Rectangle");
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let map = EditSpaceMap::identity();
        let (_, _, _, translate) = roto_shape_gizmo_geometry(&node, img_rect, &map).unwrap();
        let before = roto_overlay_points(&node, roto_aspect(img_rect));

        let drag = roto_shape_drag_at(&mut node, translate, img_rect, &map).unwrap();
        assert_eq!(drag.kind, RotoShapeHandle::Translate);
        apply_overlay_drag(
            &mut node,
            OverlayDrag::RotoShapeTranslate,
            translate + Vec2::new(10.0, -5.0),
            img_rect,
            1.0,
            false,
            &[],
            &map,
            Some(drag),
        );

        let shapes = engine::roto::decode(&node);
        assert!((shapes[0].translate[0] - 0.1).abs() < 1e-5);
        assert!((shapes[0].translate[1] + 0.05).abs() < 1e-5);
        let after = roto_overlay_points(&node, roto_aspect(img_rect));
        for (a, b) in after.iter().zip(before.iter()) {
            assert!((a.pos[0] - b.pos[0] - 0.1).abs() < 1e-5);
            assert!((a.pos[1] - b.pos[1] + 0.05).abs() < 1e-5);
        }
    }

    #[test]
    fn translating_a_parent_shape_carries_its_child() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        let parent = engine::roto::add_shape(&mut node, 1, "Parent");
        let child = engine::roto::add_shape(&mut node, 1, "Child");
        let mut shapes = engine::roto::decode(&node);
        shapes[child].parent = Some("Parent".into());
        engine::roto::encode(&mut node, &shapes);
        engine::roto::activate(&mut node, parent);

        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let map = EditSpaceMap::identity();
        let shapes = engine::roto::decode(&node);
        let before = engine::roto::effective_item_transform(&shapes[child], &shapes, &[], 1.0)
            .apply_point([0.5, 0.5]);
        let (_, _, _, translate) = roto_shape_gizmo_geometry(&node, img_rect, &map).unwrap();
        let drag = roto_shape_drag_at(&mut node, translate, img_rect, &map).unwrap();
        apply_overlay_drag(
            &mut node,
            OverlayDrag::RotoShapeTranslate,
            translate + Vec2::new(10.0, -5.0),
            img_rect,
            1.0,
            false,
            &[],
            &map,
            Some(drag),
        );
        let shapes = engine::roto::decode(&node);
        let after = engine::roto::effective_item_transform(&shapes[child], &shapes, &[], 1.0)
            .apply_point([0.5, 0.5]);
        assert!((after[0] - before[0] - 0.1).abs() < 1e-5);
        assert!((after[1] - before[1] + 0.05).abs() < 1e-5);
    }

    #[test]
    fn roto_pivot_markers_show_only_visible_vector_shapes() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        let visible = engine::roto::add_shape(&mut node, 1, "Visible");
        let hidden = engine::roto::add_shape(&mut node, 1, "Hidden");
        let unused = engine::roto::add_shape(&mut node, 1, "Unused");
        let mut shapes = engine::roto::decode(&node);
        shapes[hidden].visible = false;
        shapes[unused].used = false;
        shapes.push(engine::roto::RotoShapeData {
            item_type: engine::roto::ITEM_BRUSH,
            ..engine::roto::RotoShapeData::default()
        });
        engine::roto::encode(&mut node, &shapes);

        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let markers = roto_shape_pivot_positions(&node, img_rect, &EditSpaceMap::identity());
        assert_eq!(markers.len(), 1, "hidden, unused and paint items get no pivot dot");
        assert_eq!(markers[0].0, visible);
        assert!((markers[0].1 - Pos2::new(50.0, 50.0)).length() < 1e-4);
    }

    #[test]
    fn roto_pivot_markers_follow_parent_and_layer_transforms() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        let parent = engine::roto::add_shape(&mut node, 1, "Parent");
        let child = engine::roto::add_shape(&mut node, 1, "Child");
        let mut shapes = engine::roto::decode(&node);
        shapes[child].parent = Some("Parent".into());
        shapes[child].pivot = [0.3, 0.4];
        shapes[parent].translate = [0.1, -0.05];
        engine::roto::encode(&mut node, &shapes);
        engine::roto::encode_layers(
            &mut node,
            &[engine::roto::RotoLayerData {
                name: "Layer 1".into(),
                translate: [0.02, 0.0],
                ..engine::roto::RotoLayerData::default()
            }],
        );

        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let markers = roto_shape_pivot_positions(&node, img_rect, &EditSpaceMap::identity());
        let parent_dot = markers
            .iter()
            .find(|(index, _)| *index == parent)
            .map(|(_, p)| *p)
            .unwrap();
        let child_dot = markers
            .iter()
            .find(|(index, _)| *index == child)
            .map(|(_, p)| *p)
            .unwrap();
        assert!((parent_dot - Pos2::new(62.0, 45.0)).length() < 1e-4);
        assert!((child_dot - Pos2::new(42.0, 35.0)).length() < 1e-4);
    }

    #[test]
    fn roto_pivot_marker_uses_the_stored_pivot_not_the_gizmo_centre() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        engine::roto::add_shape(&mut node, 1, "Rectangle");
        let mut shapes = engine::roto::decode(&node);
        shapes[0].pivot = [0.25, 0.25];
        engine::roto::encode(&mut node, &shapes);

        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let map = EditSpaceMap::identity();
        let markers = roto_shape_pivot_positions(&node, img_rect, &map);
        assert_eq!(markers.len(), 1);
        assert!((markers[0].1 - Pos2::new(25.0, 25.0)).length() < 1e-4);

        let (center, _, _, _) = roto_shape_gizmo_geometry(&node, img_rect, &map).unwrap();
        assert!(
            (center - markers[0].1).length() > 10.0,
            "the gizmo cross marks the bounding-box centre, not the stored pivot"
        );
    }

    #[test]
    fn a_rotated_roto_shape_keeps_its_pixel_distances_on_a_wide_frame() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        node.set_points(
            "points",
            vec![
                MaskPoint::linear([0.20, 0.20], 0.0),
                MaskPoint::linear([0.60, 0.20], 0.0),
                MaskPoint::linear([0.60, 0.60], 0.0),
                MaskPoint::linear([0.20, 0.60], 0.0),
            ],
        );
        engine::roto::ensure_viewer_shape(&mut node);
        engine::roto::commit_active(&mut node);
        let mut shapes = engine::roto::decode(&node);
        shapes[0].closed = true;
        shapes[0].pivot = [0.40, 0.40];
        shapes[0].rotate = 37.0;
        engine::roto::encode(&mut node, &shapes);

        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0));
        let aspect = roto_aspect(img_rect);
        let shown = roto_overlay_points(&node, aspect);
        let raw = node.points("points");
        let distances = |pts: &[[f32; 2]]| -> Vec<f32> {
            let mut out = Vec::new();
            for i in 0..pts.len() {
                for j in (i + 1)..pts.len() {
                    out.push(
                        ((pts[i][0] - pts[j][0]) * 1920.0).hypot(
                            (pts[i][1] - pts[j][1]) * 1080.0,
                        ),
                    );
                }
            }
            out
        };
        let before = distances(
            &raw.iter().map(|p| p.pos).collect::<Vec<_>>(),
        );
        let after = distances(
            &shown.iter().map(|p| p.pos).collect::<Vec<_>>(),
        );
        for (a, b) in before.iter().zip(after.iter()) {
            assert!(
                (a - b).abs() / a.max(1.0) < 1e-4,
                "a rotated Roto shape must keep its pixel distances: {a} vs {b}"
            );
        }
        let item = active_roto_item(&node).unwrap();
        for point in &raw {
            let transformed = roto_shape_transform_point(&item, point.pos, aspect);
            let back = roto_shape_inverse_point(&item, transformed, aspect);
            assert!((back[0] - point.pos[0]).abs() < 1e-4);
            assert!((back[1] - point.pos[1]).abs() < 1e-4);
        }
    }

    #[test]
    fn roto_gizmo_stays_axis_aligned_and_the_same_size_while_rotating() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        node.set_points(
            "points",
            vec![
                MaskPoint::linear([0.20, 0.20], 0.0),
                MaskPoint::linear([0.60, 0.20], 0.0),
                MaskPoint::linear([0.60, 0.60], 0.0),
                MaskPoint::linear([0.20, 0.60], 0.0),
            ],
        );
        engine::roto::ensure_viewer_shape(&mut node);
        engine::roto::commit_active(&mut node);
        let mut shapes = engine::roto::decode(&node);
        shapes[0].closed = true;
        shapes[0].pivot = [0.40, 0.40];
        engine::roto::encode(&mut node, &shapes);

        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0));
        let map = EditSpaceMap::identity();
        let before = roto_shape_gizmo_geometry(&node, img_rect, &map).unwrap();
        let mut shapes = engine::roto::decode(&node);
        shapes[0].rotate = 57.0;
        engine::roto::encode(&mut node, &shapes);
        let after = roto_shape_gizmo_geometry(&node, img_rect, &map).unwrap();

        for (center, rotate, scale, translate) in [before, after] {
            assert!((rotate.x - center.x).abs() < 1e-4, "rotate stem stays vertical");
            assert!((scale.y - center.y).abs() < 1e-4, "scale stem stays horizontal");
            assert!((translate.x - center.x).abs() < 1e-4, "translate stem stays vertical");
            assert!(
                (center.distance(rotate) - center.distance(scale)).abs() < 1e-4,
                "rotate and scale arms keep the same pixel radius"
            );
            assert!(
                (center.distance(rotate) - center.distance(translate)).abs() < 1e-4,
                "all three arms keep the same pixel radius"
            );
        }
        assert!(
            (before.0.distance(before.1) - after.0.distance(after.1)).abs() < 1e-3,
            "the gizmo radius must not change when the item rotates"
        );
    }

    #[test]
    fn removing_a_mask_point_keeps_the_remaining_outline() {
        let mut node = Node::new(1, NodeKind::Roto, "Mask".into(), [0.0, 0.0]);
        node.set_points(
            "points",
            vec![
                MaskPoint::linear([0.2, 0.2], 0.0),
                MaskPoint::linear([0.8, 0.2], 0.0),
                MaskPoint::linear([0.8, 0.8], 0.0),
                MaskPoint::linear([0.2, 0.8], 0.0),
            ],
        );
        engine::roto::ensure_viewer_shape(&mut node);
        assert!(engine::roto::close_active(&mut node));

        assert!(remove_mask_point(&mut node, 2));
        let points = node.points("points");
        assert_eq!(points.len(), 3);
        assert!((points[2].pos[0] - 0.2).abs() < 1e-6);
        assert!((points[2].pos[1] - 0.8).abs() < 1e-6);
        let shapes = engine::roto::decode(&node);
        assert_eq!(shapes[0].points.len(), 3, "layered item must follow viewer edit");
    }

    #[test]
    fn removing_a_point_keeps_the_minimum_closed_spline() {
        let mut node = Node::new(1, NodeKind::Roto, "Mask".into(), [0.0, 0.0]);
        node.set_points(
            "points",
            vec![
                MaskPoint::linear([0.2, 0.2], 0.0),
                MaskPoint::linear([0.8, 0.2], 0.0),
                MaskPoint::linear([0.5, 0.8], 0.0),
            ],
        );
        engine::roto::ensure_viewer_shape(&mut node);
        assert!(engine::roto::close_active(&mut node));
        assert!(!remove_mask_point(&mut node, 1));
        assert_eq!(node.points("points").len(), 3);
    }

    #[test]
    fn clicking_an_ellipse_adds_a_smooth_point() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        node.param_mut("shape").unwrap().value = crate::model::Value::Enum(2);
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        add_mask_point(&mut node, screen_pos([0.8, 0.5], img_rect, &EditSpaceMap::identity()), img_rect, &EditSpaceMap::identity());
        assert!(node.points("points")[0].smooth);
    }

    #[test]
    fn dragging_a_selected_point_moves_the_whole_selection() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        let mut first = MaskPoint::linear([0.25, 0.25], 0.0);
        first.in_handle = [-0.02, 0.01];
        node.set_points(
            "points",
            vec![
                first,
                MaskPoint::linear([0.75, 0.25], 0.0),
                MaskPoint::linear([0.75, 0.75], 0.0),
                MaskPoint::linear([0.25, 0.75], 0.0),
            ],
        );
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let before = node.points("points");

        apply_overlay_drag(
            &mut node,
            OverlayDrag::Point(0),
            screen_pos([0.35, 0.35], img_rect, &EditSpaceMap::identity()),
            img_rect,
            1.0,
            true,
            &[0, 1],
            &EditSpaceMap::identity(),
            None,
        );

        let after = node.points("points");
        for &i in &[0, 1] {
            assert!((after[i].pos[0] - before[i].pos[0] - 0.10).abs() < 1e-6);
            assert!((after[i].pos[1] - before[i].pos[1] - 0.10).abs() < 1e-6);
        }
        assert!((after[0].in_handle[0] - before[0].in_handle[0] - 0.10).abs() < 1e-6);
        assert!((after[0].in_handle[1] - before[0].in_handle[1] - 0.10).abs() < 1e-6);
        assert_eq!(after[2].pos, before[2].pos);
        assert_eq!(after[3].pos, before[3].pos);
    }

    #[test]
    fn shift_click_toggles_points_in_the_selection() {
        let mut st = ViewerState::default();
        toggle_mask_point_selection(&mut st, 7, 2);
        assert_eq!(st.mask_selection, Some((7, vec![2])));
        toggle_mask_point_selection(&mut st, 7, 4);
        assert_eq!(st.mask_selection, Some((7, vec![2, 4])));
        toggle_mask_point_selection(&mut st, 7, 2);
        assert_eq!(st.mask_selection, Some((7, vec![4])));
        toggle_mask_point_selection(&mut st, 7, 4);
        assert_eq!(st.mask_selection, None);
    }

    #[test]
    fn viewer_clicks_on_an_empty_roto_seed_a_renderable_mask() {
        use crate::model::Format;

        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        assert!(engine::roto::decode(&node).is_empty());
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        for p in [[10.0, 10.0], [45.0, 10.0], [45.0, 90.0], [10.0, 90.0]] {
            add_mask_point(&mut node, Pos2::new(p[0], p[1]), img_rect, &EditSpaceMap::identity());
        }
        let shapes = engine::roto::decode(&node);
        assert_eq!(shapes.len(), 1, "viewer clicks must create a shape item");
        assert_eq!(shapes[0].points.len(), 4);
        assert!(engine::roto::active_is_open(&node), "drawn shape starts open");

        node.set_points(
            "points",
            vec![
                MaskPoint::linear([0.0, 0.0], 0.0),
                MaskPoint::linear([0.45, 0.0], 0.0),
                MaskPoint::linear([0.45, 1.0], 0.0),
                MaskPoint::linear([0.0, 1.0], 0.0),
            ],
        );
        node.set_f("softness", 0.0);
        let fmt = Format {
            width: 8,
            height: 8,
            fps: 24.0,
            start: 1,
            end: 10,
        };
        let open_matte = engine::roto::render_node(&node, 1, &fmt);
        assert!(
            open_matte.pixel_at(2, 4)[3] < 0.1,
            "an open shape must not cut a hole"
        );

        assert!(engine::roto::close_active(&mut node));
        assert!(!engine::roto::active_is_open(&node));
        let matte = engine::roto::render_node(&node, 1, &fmt);
        assert!(matte.pixel_at(2, 4)[3] > 0.9, "inside the drawn matte");
        assert!(matte.pixel_at(6, 4)[3] < 0.1, "outside the drawn matte");
    }

    #[test]
    fn drawn_roto_points_append_until_the_first_point_is_clicked() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        for p in [[10.0, 10.0], [90.0, 10.0], [90.0, 90.0]] {
            add_mask_point(&mut node, Pos2::new(p[0], p[1]), img_rect, &EditSpaceMap::identity());
        }
        let points = node.points("points");
        assert_eq!(points.len(), 3);
        assert!((points[0].pos[0] - 0.1).abs() < 1e-6);
        assert!(engine::roto::active_is_open(&node));

        // A point placed on an earlier segment still extends the open chain.
        add_mask_point(&mut node, Pos2::new(50.0, 10.0), img_rect, &EditSpaceMap::identity());
        let points = node.points("points");
        assert_eq!(points.len(), 4);
        assert!((points[3].pos[0] - 0.5).abs() < 1e-6);

        assert!(roto_close_click(
            &node,
            Pos2::new(10.0, 10.0),
            img_rect,
            1.0,
            &EditSpaceMap::identity()
        ));
        assert!(!roto_close_click(
            &node,
            Pos2::new(90.0, 90.0),
            img_rect,
            1.0,
            &EditSpaceMap::identity()
        ));
        assert!(engine::roto::close_active(&mut node));
        assert!(!roto_close_click(
            &node,
            Pos2::new(10.0, 10.0),
            img_rect,
            1.0,
            &EditSpaceMap::identity()
        ));
    }

    #[test]
    fn mask_marquee_selects_every_point_inside_the_band() {
        let mut node = Node::new(1, NodeKind::Roto, "Mask".into(), [0.0, 0.0]);
        node.set_points(
            "points",
            vec![
                MaskPoint::new([0.25, 0.25], 0.0),
                MaskPoint::new([0.75, 0.25], 0.0),
                MaskPoint::new([0.75, 0.75], 0.0),
                MaskPoint::new([0.25, 0.75], 0.0),
            ],
        );
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let band = Rect::from_two_pos(Pos2::new(20.0, 20.0), Pos2::new(80.0, 40.0));

        assert_eq!(select_mask_points_in_rect(&node, band, img_rect, &EditSpaceMap::identity()), vec![0, 1]);
        assert!(select_mask_points_in_rect(
            &node,
            Rect::from_two_pos(Pos2::new(5.0, 5.0), Pos2::new(10.0, 10.0)),
            img_rect,
            &EditSpaceMap::identity()
        )
        .is_empty());
    }

    #[test]
    fn roto_plain_drag_starts_a_marquee_only_on_empty_spline_space() {
        let mut node = Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        node.set_points(
            "points",
            vec![
                MaskPoint::linear([0.25, 0.25], 0.0),
                MaskPoint::linear([0.75, 0.25], 0.0),
                MaskPoint::linear([0.75, 0.75], 0.0),
                MaskPoint::linear([0.25, 0.75], 0.0),
            ],
        );
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let empty = Pos2::new(50.0, 50.0);

        assert!(roto_plain_drag_selects(&node, empty, img_rect, None));

        let on_point = hit_mask_handle(
            &node,
            screen_pos([0.25, 0.25], img_rect, &EditSpaceMap::identity()),
            img_rect,
            1.0,
            &EditSpaceMap::identity(),
        );
        assert!(on_point.is_some());
        assert!(!roto_plain_drag_selects(&node, empty, img_rect, on_point));
        assert!(!roto_plain_drag_selects(
            &node,
            Pos2::new(-5.0, 50.0),
            img_rect,
            None
        ));

        engine::roto::set_paint_tool(&mut node, 1);
        assert!(!roto_plain_drag_selects(&node, empty, img_rect, None));
    }

    #[test]
    fn mask_point_style_shortcuts_collapse_and_restore_the_selection() {
        let mut node = Node::new(1, NodeKind::Roto, "Mask".into(), [0.0, 0.0]);
        let mut first = MaskPoint::new([0.5, 0.25], 0.0);
        first.in_handle = [-0.06, 0.01];
        first.out_handle = [0.06, -0.01];
        let mut second = MaskPoint::new([0.75, 0.5], 0.0);
        second.in_handle = [-0.04, 0.0];
        second.out_handle = [0.04, 0.0];
        node.set_points(
            "points",
            vec![
                first,
                second,
                MaskPoint::new([0.5, 0.75], 0.0),
                MaskPoint::new([0.25, 0.5], 0.0),
            ],
        );

        assert_eq!(mask_drag_index(OverlayDrag::InHandle(2)), Some(2));
        assert_eq!(mask_drag_index(OverlayDrag::Feather(2)), Some(2));
        assert_eq!(mask_drag_index(OverlayDrag::RampStart), None);

        let selected = [0usize, 1];
        assert!(set_mask_points_smooth(&mut node, &selected, false));
        let points = node.points("points");
        for &i in &selected {
            assert!(!points[i].smooth, "point {} stayed smooth", i);
            assert_eq!(points[i].in_handle, [0.0, 0.0]);
            assert_eq!(points[i].out_handle, [0.0, 0.0]);
        }
        assert!(!set_mask_points_smooth(&mut node, &selected, false), "C is idempotent");

        assert!(set_mask_points_smooth(&mut node, &selected, true));
        let points = node.points("points");
        for &i in &selected {
            assert!(points[i].smooth, "point {} stayed a corner", i);
            assert_eq!(points[i].in_handle, [0.0, 0.0]);
            assert_eq!(points[i].out_handle, [0.0, 0.0]);
        }
        assert!(!set_mask_points_smooth(&mut node, &selected, true), "Z is idempotent");
        assert!(!set_mask_points_smooth(&mut node, &[99], false));
        assert!(!set_mask_points_smooth(&mut node, &[], false));
    }

    #[test]
    fn grid_points_hit_and_drag_in_viewer_space() {
        let mut node = Node::new(1, NodeKind::GridWarp, "GridWarp".into(), [0.0, 0.0]);
        node.set_points(
            "points",
            vec![
                MaskPoint::new([0.25, 0.25], 0.0),
                MaskPoint::new([0.75, 0.25], 0.0),
                MaskPoint::new([0.75, 0.75], 0.0),
                MaskPoint::new([0.25, 0.75], 0.0),
            ],
        );
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let near = screen_pos([0.25, 0.25], img_rect, &EditSpaceMap::identity()) + Vec2::new(8.0, 0.0);
        assert_eq!(hit_grid_point(&node, near, img_rect), Some(0));
        assert_eq!(hit_grid_point(&node, Pos2::new(50.0, 50.0), img_rect), None);

        assert!(apply_grid_drag(
            &mut node,
            0,
            Pos2::new(80.0, 70.0),
            img_rect
        ));
        assert_eq!(node.points("points")[0].pos, [0.8, 0.7]);
        assert!(!apply_grid_drag(
            &mut node,
            0,
            Pos2::new(80.0, 70.0),
            img_rect
        ));
        assert!(!apply_grid_drag(
            &mut node,
            9,
            Pos2::new(10.0, 10.0),
            img_rect
        ));
    }

    #[test]
    fn grid_drag_subtracts_the_evaluated_wiggle_offset() {
        let mut node = Node::new(1, NodeKind::GridWarp, "GridWarp".into(), [0.0, 0.0]);
        node.set_points("points", super::super::super::model::node::grid_warp_points(3, 3));
        let drag = GridDrag {
            index: 4,
            // The overlay point is displayed 0.1 to the right of the stored
            // mesh point because a wiggle expression is active.
            start: [0.6, 0.5],
            raw_start: [0.5, 0.5],
        };
        assert!(apply_grid_drag_delta(&mut node, drag, [0.62, 0.5]));
        let moved = node.points("points")[4].pos;
        assert!((moved[0] - 0.52).abs() < 1e-6, "drag must be a delta: {moved:?}");
        assert!((moved[1] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn grid_expression_actions_target_the_points_parameter() {
        let mut node = Node::new(1, NodeKind::GridWarp, "GridWarp".into(), [0.0, 0.0]);
        let expr = crate::model::node::grid_wiggle_expression(ExpressionLanguage::Native);

        assert!(apply_grid_wiggle(&mut node, 20.0));
        assert_eq!(node.f("wiggle_amount"), 20.0);
        assert_eq!(
            node.param("points").unwrap().expression.as_deref(),
            Some(expr.as_str())
        );
        assert!(!apply_grid_wiggle(&mut node, 20.0));
        assert!(apply_grid_wiggle(&mut node, 50.0));
        assert_eq!(node.f("wiggle_amount"), 50.0);
        assert_eq!(node.param("points").unwrap().expression.as_deref(), Some(expr.as_str()));

        let wave = crate::model::node::grid_wave_expression();
        assert!(crate::model::node::set_grid_wave(&mut node));
        assert_eq!(node.f("wave_amount"), crate::model::node::GRID_WAVE_AMOUNT_DEFAULT);
        assert_eq!(node.i("wave_axis"), 0);
        assert_eq!(
            node.param("points").unwrap().expression.as_deref(),
            Some(wave.as_str())
        );
        assert_eq!(
            node.param("points").unwrap().expression_language,
            ExpressionLanguage::Python
        );
        assert!(!crate::model::node::set_grid_wave(&mut node));

        assert!(key_grid_points(&mut node, 12));
        assert!(node.param("points").unwrap().is_animated());
        assert!(clear_grid_expression(&mut node));
        assert_eq!(node.param("points").unwrap().expression, None);
        assert!(!clear_grid_expression(&mut node));
    }

    #[test]
    fn grid_drag_creates_a_key_once_the_mesh_is_animated() {
        let mut node = Node::new(1, NodeKind::GridWarp, "GridWarp".into(), [0.0, 0.0]);
        let base = node.points("points");
        node.param_mut("points")
            .unwrap()
            .set_key(1.0, Value::Points(base.clone()), Interp::Linear);
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));

        assert!(apply_grid_drag(
            &mut node,
            4,
            Pos2::new(70.0, 80.0),
            img_rect
        ));
        commit_mask_points(&mut node, 20, false);

        let param = node.param("points").unwrap();
        let Value::Points(at_key) = param.value_at(20.0) else {
            panic!("animated grid points should stay a points value");
        };
        assert_eq!(at_key[4].pos, [0.7, 0.8]);
        assert_eq!(at_key.len(), base.len());
    }

    #[test]
    fn grid_overlay_extrapolates_flat_edges_instead_of_bowing_them() {
        let mut points = Vec::new();
        for r in 0..3 {
            for c in 0..3 {
                points.push([c as f32 * 0.5, r as f32 * 0.5]);
            }
        }
        assert_eq!(grid_mesh_point(&points, 3, 3, -1, 0), [-0.5, 0.0]);
        assert_eq!(grid_mesh_point(&points, 3, 3, 3, 0), [1.5, 0.0]);
        assert_eq!(grid_mesh_point(&points, 3, 3, 0, -1), [0.0, -0.5]);
        assert_eq!(grid_mesh_point(&points, 3, 3, 2, 3), [1.0, 1.5]);
    }

    #[test]
    fn tracker_size_controls_write_integer_pixels() {
        let mut node = Node::new(1, NodeKind::Tracking2D, "Track".into(), [0.0, 0.0]);
        assert_eq!(node.v2("pattern"), [21.0, 21.0]);
        assert_eq!(node.v2("search"), [71.0, 71.0]);
        assert!(set_size_param(&mut node, "pattern", [33.0, 17.0]));
        assert!(!set_size_param(&mut node, "search", [71.0, 71.0]));
        assert_eq!(node.v2("pattern"), [33.0, 17.0]);
        assert_eq!(node.v2("search"), [71.0, 71.0]);
    }

    #[test]
    fn tracker_box_handles_resize_one_axis_or_scale_both() {
        let mut node = Node::new(1, NodeKind::Tracking2D, "Track".into(), [0.0, 0.0]);
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        let center = screen_pos([0.5, 0.5], img_rect, &EditSpaceMap::identity());
        let drag = |node: &mut Node, handle, to: Vec2| {
            apply_track_size_drag(node, handle, center + to, img_rect, 1.0, None)
        };

        // The right mid-edge handle of the search box changes width only.
        let handle = hit_track_handle(
            &node,
            center + Vec2::new(71.0 * 0.5, 0.0),
            img_rect,
            1.0,
            None,
        );
        assert_eq!(handle, Some(OverlayDrag::SearchSize(3)));
        assert!(drag(&mut node, handle.unwrap(), Vec2::new(50.0, 0.0)));
        assert_eq!(node.v2("search"), [100.0, 71.0]);

        // The bottom mid-edge handle changes height only.
        let handle = hit_track_handle(
            &node,
            center + Vec2::new(0.0, 71.0 * 0.5),
            img_rect,
            1.0,
            None,
        );
        assert_eq!(handle, Some(OverlayDrag::SearchSize(5)));
        assert!(drag(&mut node, handle.unwrap(), Vec2::new(0.0, 90.0)));
        assert_eq!(node.v2("search"), [100.0, 180.0]);

        // The same two independent edges work on the pattern.
        let handle = hit_track_handle(
            &node,
            center + Vec2::new(21.0 * 0.5, 0.0),
            img_rect,
            1.0,
            None,
        );
        assert_eq!(handle, Some(OverlayDrag::PatternSize(3)));
        assert!(drag(&mut node, handle.unwrap(), Vec2::new(20.0, 0.0)));
        assert_eq!(node.v2("pattern"), [40.0, 21.0]);
        let handle = hit_track_handle(
            &node,
            center + Vec2::new(0.0, -21.0 * 0.5),
            img_rect,
            1.0,
            None,
        );
        assert_eq!(handle, Some(OverlayDrag::PatternSize(1)));
        assert!(drag(&mut node, handle.unwrap(), Vec2::new(0.0, -15.0)));
        assert_eq!(node.v2("pattern"), [40.0, 30.0]);

        // A corner scales both axes by the same factor.
        let handle = hit_track_handle(
            &node,
            center + Vec2::new(20.0, 15.0),
            img_rect,
            1.0,
            None,
        );
        assert_eq!(handle, Some(OverlayDrag::PatternSize(4)));
        assert!(drag(&mut node, handle.unwrap(), Vec2::new(30.0, 22.5)));
        assert_eq!(node.v2("pattern"), [60.0, 45.0]);

        // Corners of the search box scale it too, keeping its current aspect.
        let handle = hit_track_handle(
            &node,
            center + Vec2::new(50.0, 90.0),
            img_rect,
            1.0,
            None,
        );
        assert_eq!(handle, Some(OverlayDrag::SearchSize(4)));
        assert!(drag(&mut node, handle.unwrap(), Vec2::new(80.0, 144.0)));
        let search = node.v2("search");
        assert!((search[0] / 100.0 - search[1] / 180.0).abs() < 1e-6);
        assert_eq!(search, [160.0, 288.0]);
    }

    #[test]
    fn tracker_resize_keeps_the_pattern_inside_the_search() {
        let mut node = Node::new(1, NodeKind::Tracking2D, "Track".into(), [0.0, 0.0]);
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        let center = screen_pos([0.5, 0.5], img_rect, &EditSpaceMap::identity());
        // Pulling a pattern corner far past the search window is clamped on
        // both axes, so the pattern can never become the search itself.
        assert!(apply_track_size_drag(
            &mut node,
            OverlayDrag::PatternSize(4),
            center + Vec2::new(500.0, 500.0),
            img_rect,
            1.0,
            None
        ));
        assert_eq!(node.v2("pattern"), [69.0, 69.0]);

        // Shrinking the search below the pattern is rejected the same way.
        let _ = apply_track_size_drag(
            &mut node,
            OverlayDrag::SearchSize(1),
            center + Vec2::new(0.0, -5.0),
            img_rect,
            1.0,
            None
        );
        assert!(node.v2("search")[1] >= node.v2("pattern")[1] + 2.0);
    }

    #[test]
    fn tracker_zoom_crop_follows_the_active_track() {
        let mut node = Node::new(1, NodeKind::Tracking2D, "Track".into(), [0.0, 0.0]);
        node.set_points(
            "points",
            vec![
                MaskPoint::new([0.2, 0.4], 0.0),
                MaskPoint::new([0.8, 0.6], 0.0),
            ],
        );
        node.param_mut("track").unwrap().value = Value::Int(1);
        node.param_mut("search").unwrap().value = Value::Vec2([40.0, 20.0]);

        let (crop, point, search, pattern) = tracker_zoom_crop(&node, None, [100, 50]).unwrap();
        assert_eq!(point, [0.8, 0.6]);
        assert!((crop.center().x - 0.8).abs() < 1e-5 && (crop.center().y - 0.6).abs() < 1e-5);
        assert!((crop.size().x - 0.4).abs() < 1e-5 && (crop.size().y - 0.4).abs() < 1e-5);
        assert_eq!(search, [40.0, 20.0]);
        assert_eq!(pattern, [21.0, 21.0]);

        // A track on the border moves the crop inside the frame without
        // moving the reported point: the crosshair stays on the feature.
        node.set_points("points", vec![MaskPoint::new([0.99, 0.99], 0.0)]);
        node.param_mut("track").unwrap().value = Value::Int(0);
        let (crop, point, _, _) = tracker_zoom_crop(&node, None, [100, 50]).unwrap();
        assert_eq!(point, [0.99, 0.99]);
        assert!((crop.max.x - 1.0).abs() < 1e-6);
        assert!((crop.max.y - 1.0).abs() < 1e-6);
        assert!((crop.min.x - 0.6).abs() < 1e-5);
        assert!((crop.min.y - 0.6).abs() < 1e-5);

        let planar = Node::new(2, NodeKind::PlanarTracker, "Plane".into(), [0.0, 0.0]);
        assert!(tracker_zoom_crop(&planar, None, [100, 50]).is_none());
    }

    #[test]
    fn tracker_zoom_layout_places_the_pattern_where_the_track_is() {
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        let crop = Rect::from_min_max(Pos2::new(0.8, 0.5), Pos2::new(1.0, 1.0));
        let (search_rect, pattern_rect) =
            zoom_box_layout(viewport, crop, [0.95, 0.75], [100.0, 50.0], [20.0, 10.0]);
        assert!((search_rect.size() - viewport.size()).length() < 1e-5);
        assert!((pattern_rect.size() - Vec2::new(40.0, 20.0)).length() < 1e-5);
        assert!(
            (pattern_rect.center() - Pos2::new(150.0, 50.0)).length() < 1e-3,
            "pattern centre {:?}",
            pattern_rect.center()
        );
    }

    #[test]
    fn track_point_edits_create_linear_keys() {
        let mut node = Node::new(1, NodeKind::Tracking2D, "Track".into(), [0.0, 0.0]);
        node.set_points("points", vec![MaskPoint::new([0.3, 0.4], 0.0)]);
        commit_track_points(&mut node, 12, false);
        assert!(!node.param("points").unwrap().is_animated());

        commit_track_points(&mut node, 12, true);
        let p = node.param("points").unwrap();
        assert_eq!(p.keys.len(), 1);
        assert_eq!(p.keys[0].interp, Interp::Linear);

        node.set_points("points", vec![MaskPoint::new([0.6, 0.4], 0.0)]);
        commit_track_points(&mut node, 22, false);
        assert_eq!(node.param("points").unwrap().keys.len(), 2);
    }

    #[test]
    fn spline_feather_normal_points_outside() {
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let points = vec![
            MaskPoint::new([0.25, 0.25], 0.0),
            MaskPoint::new([0.75, 0.25], 0.0),
            MaskPoint::new([0.75, 0.75], 0.0),
            MaskPoint::new([0.25, 0.75], 0.0),
        ];
        let winding = mask_winding_sign(&points, img_rect, &EditSpaceMap::identity());
        assert_eq!(winding, 1.0);
        let normal = mask_outward_normal(&points, 0, img_rect, winding, &EditSpaceMap::identity());
        assert!(normal.y < -0.5, "top-left feather handle should point up");
    }

    #[test]
    fn track_spline_passes_through_every_keyed_position() {
        let keys = [
            Pos2::new(10.0, 20.0),
            Pos2::new(30.0, 10.0),
            Pos2::new(60.0, 40.0),
        ];
        let samples = spline_samples(&keys, 8);
        assert!(samples.len() > keys.len());
        assert_eq!(samples[0], keys[0]);
        assert!(samples
            .windows(2)
            .any(|pair| (pair[0] - keys[1]).length() < 0.01));
        assert_eq!(*samples.last().unwrap(), keys[2]);
    }

    #[test]
    fn relight_lamp_hits_the_image_border_and_snaps_when_dragged() {
        let img_rect = Rect::from_min_size(Pos2::new(100.0, 80.0), Vec2::new(200.0, 100.0));
        let mut node = Node::new(
            1,
            NodeKind::Relight2D,
            "Relight2D1".into(),
            [0.0, 0.0],
        );
        let values = RelightGizmoValues::from_node(&node);
        let lamp = relight_handle_screen(&node, img_rect, Some(values));
        assert!((lamp.x - img_rect.right()).abs() < 1e-4);
        assert!((lamp.y - (img_rect.top() + 62.0)).abs() < 1e-4);
        assert!(hit_relight_handle(&node, lamp, img_rect, Some(values)));
        assert!(!hit_relight_handle(
            &node,
            Pos2::new(img_rect.center().x, img_rect.center().y),
            img_rect,
            Some(values)
        ));

        let inside = Pos2::new(img_rect.left() + 10.0, img_rect.top() + 50.0);
        assert!(apply_relight_drag(&mut node, inside, img_rect, 0, false));
        assert_eq!(node.f("light_x"), 0.0);
        assert!((node.f("light_y") - 0.5).abs() < 1e-4);
    }

    #[test]
    fn transform_handles_hit_test_and_drag_in_viewer_space() {
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let mut node = Node::new(1, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);
        let values = TransformGizmoValues::from_node(&node);
        let shape = transform_shape(values, img_rect, Vec2::splat(1.0));

        assert_eq!(shape.center, Pos2::new(200.0, 150.0));
        assert_eq!(
            hit_transform_handle(values, shape.center, img_rect, Vec2::splat(1.0)),
            Some(TransformHandle::Move)
        );
        assert_eq!(
            hit_transform_handle(values, shape.top, img_rect, Vec2::splat(1.0)),
            Some(TransformHandle::Rotate)
        );
        assert_eq!(
            hit_transform_handle(values, shape.right, img_rect, Vec2::splat(1.0)),
            Some(TransformHandle::ScaleX)
        );
        assert_eq!(
            hit_transform_handle(values, shape.bottom, img_rect, Vec2::splat(1.0)),
            Some(TransformHandle::ScaleY)
        );
        assert_eq!(
            hit_transform_handle(values, shape.left, img_rect, Vec2::splat(1.0)),
            Some(TransformHandle::ScaleAll)
        );
        assert_eq!(
            hit_transform_handle(values, shape.ring[6], img_rect, Vec2::splat(1.0)),
            Some(TransformHandle::Rotate),
            "the ring itself is the Rotate handle"
        );
        assert_eq!(
            hit_transform_handle(values, Pos2::new(20.0, 20.0), img_rect, Vec2::splat(1.0)),
            None
        );

        let start = shape.center;
        let mut drag = TransformDrag {
            kind: TransformHandle::Move,
            origin: start,
            pivot: start,
            start: values,
            values,
            last_pointer_angle: 0.0,
        };
        assert!(apply_transform_drag(
            &mut node,
            &mut drag,
            start + Vec2::new(20.0, 10.0),
            Vec2::splat(1.0),
            false,
            false,
            1,
            false,
        ));
        assert!((node.f("x") - 20.0).abs() < 1e-4);
        assert!((node.f("y") - 10.0).abs() < 1e-4);
        assert!(!node.param("x").unwrap().is_animated());
    }

    #[test]
    fn transform_rotate_and_scale_drives_update_the_right_parameters() {
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let values = TransformGizmoValues::from_node(&Node::new(
            1,
            NodeKind::Transform,
            "Transform1".into(),
            [0.0, 0.0],
        ));
        let shape = transform_shape(values, img_rect, Vec2::splat(1.0));
        let larger = 1.5;
        let smaller = 0.5;
        let widest = 1.25;

        let mut rotate_node = Node::new(1, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);
        let mut drag = TransformDrag {
            kind: TransformHandle::Rotate,
            origin: shape.top,
            pivot: shape.center,
            start: values,
            values,
            last_pointer_angle: pointer_angle(shape.top, shape.center),
        };
        assert!(apply_transform_drag(
            &mut rotate_node,
            &mut drag,
            shape.right,
            Vec2::splat(1.0),
            false,
            false,
            1,
            true,
        ));
        assert!(
            (rotate_node.f("angle") - 90.0).abs() < 1e-3,
            "quarter turn of the pointer gives {} deg, got {}",
            90.0,
            rotate_node.f("angle")
        );
        assert!(rotate_node.param("angle").unwrap().is_animated());

        let mut scale_node = Node::new(1, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);
        let mut drag = TransformDrag {
            kind: TransformHandle::ScaleX,
            origin: shape.right,
            pivot: shape.center,
            start: values,
            values,
            last_pointer_angle: 0.0,
        };
        assert!(apply_transform_drag(
            &mut scale_node,
            &mut drag,
            shape.center + Vec2::new(shape.right.x - shape.center.x, 0.0) * 1.5,
            Vec2::splat(1.0),
            false,
            false,
            1,
            false,
        ));
        assert!((scale_node.f("scale_x") - larger).abs() < 1e-3);
        assert!((scale_node.f("scale_y") - 1.0).abs() < 1e-6);

        // Passing the pivot keeps a positive scale instead of clamping to
        // the minimum and snapping when the pointer comes back.
        let mut drag = TransformDrag {
            kind: TransformHandle::ScaleX,
            origin: shape.right,
            pivot: shape.center,
            start: values,
            values,
            last_pointer_angle: 0.0,
        };
        assert!(apply_transform_drag(
            &mut scale_node,
            &mut drag,
            shape.center - Vec2::new(shape.right.x - shape.center.x, 0.0) * 0.5,
            Vec2::splat(1.0),
            false,
            false,
            1,
            false,
        ));
        assert!((scale_node.f("scale_x") - smaller).abs() < 1e-3);

        let mut drag = TransformDrag {
            kind: TransformHandle::ScaleY,
            origin: shape.bottom,
            pivot: shape.center,
            start: values,
            values,
            last_pointer_angle: 0.0,
        };
        assert!(apply_transform_drag(
            &mut scale_node,
            &mut drag,
            shape.center + Vec2::new(0.0, (shape.bottom.y - shape.center.y) * 0.5),
            Vec2::splat(1.0),
            false,
            false,
            1,
            false,
        ));
        assert!((scale_node.f("scale_y") - smaller).abs() < 1e-3);

        let mut drag = TransformDrag {
            kind: TransformHandle::ScaleAll,
            origin: shape.left,
            pivot: shape.center,
            start: values,
            values,
            last_pointer_angle: 0.0,
        };
        assert!(apply_transform_drag(
            &mut scale_node,
            &mut drag,
            shape.center + (shape.left - shape.center) * 1.25,
            Vec2::splat(1.0),
            false,
            false,
            1,
            false,
        ));
        assert!((scale_node.f("scale_x") - widest).abs() < 1e-3);
        assert!((scale_node.f("scale_y") - widest).abs() < 1e-3);
    }

    #[test]
    fn transform_rotation_accumulates_across_mouse_moves() {
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let values = TransformGizmoValues::from_node(&Node::new(
            1,
            NodeKind::Transform,
            "Transform1".into(),
            [0.0, 0.0],
        ));
        let shape = transform_shape(values, img_rect, Vec2::splat(1.0));
        let mut node = Node::new(1, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);
        let mut drag = TransformDrag {
            kind: TransformHandle::Rotate,
            origin: shape.top,
            pivot: shape.center,
            start: values,
            values,
            last_pointer_angle: pointer_angle(shape.top, shape.center),
        };

        assert!(apply_transform_drag(
            &mut node,
            &mut drag,
            shape.right,
            Vec2::splat(1.0),
            false,
            false,
            1,
            false,
        ));
        assert!((node.f("angle") - 90.0).abs() < 1e-3);
        assert!(apply_transform_drag(
            &mut node,
            &mut drag,
            shape.bottom,
            Vec2::splat(1.0),
            false,
            false,
            1,
            false,
        ));
        assert!(
            (node.f("angle") - 180.0).abs() < 1e-3,
            "the second pointer move must add to the first: {}",
            node.f("angle")
        );
        assert!(apply_transform_drag(
            &mut node,
            &mut drag,
            shape.left,
            Vec2::splat(1.0),
            false,
            false,
            1,
            false,
        ));
        assert!((node.f("angle") - 270.0).abs() < 1e-3);
    }

    #[test]
    fn transform_gizmo_uses_logical_project_pixel_scale() {
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        // The renderer scales authored translation for proxy previews, so the
        // gizmo must not double that correction from the texture size.
        let pixels = transform_pixel_scale(1.0);
        assert_eq!(pixels, Vec2::splat(1.0));

        let mut node = Node::new(1, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);
        let values = TransformGizmoValues::from_node(&node);
        let shape = transform_shape(values, img_rect, pixels);
        assert_eq!(shape.center, Pos2::new(200.0, 150.0));

        let mut drag = TransformDrag {
            kind: TransformHandle::Move,
            origin: shape.center,
            pivot: shape.center,
            start: values,
            values,
            last_pointer_angle: 0.0,
        };
        assert!(apply_transform_drag(
            &mut node,
            &mut drag,
            shape.center + Vec2::new(40.0, 20.0),
            pixels,
            false,
            false,
            1,
            false,
        ));
        assert!((node.f("x") - 40.0).abs() < 1e-4);
        assert!((node.f("y") - 20.0).abs() < 1e-4);
    }

    #[test]
    fn transform_shape_follows_translation_rotation_and_scale() {
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let values = TransformGizmoValues {
            x: 20.0,
            y: 10.0,
            angle: 90.0,
            scale_x: 2.0,
            scale_y: 0.5,
            center_x: 0.5,
            center_y: 0.5,
        };
        let shape = transform_shape(values, img_rect, Vec2::splat(1.0));
        let radius = transform_gizmo_radius(img_rect);
        assert_eq!(shape.center, Pos2::new(220.0, 160.0));
        assert!(
            shape.right.y > shape.center.y + radius,
            "Scale X handle follows a 90 degree turn"
        );
        assert!(
            (shape.top.x - shape.center.x).abs() > radius * 0.4,
            "Scale Y handle follows the same turn"
        );
    }

    #[test]
    fn transform_gizmo_stays_half_the_old_painted_size() {
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let radius = transform_gizmo_radius(img_rect);
        assert_eq!(radius, 33.0, "the old ring was 66 px on this rect");
        assert_eq!(
            transform_gizmo_radius(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(4000.0, 3000.0)
            )),
            70.0,
            "the old ring capped at 140 px"
        );
        assert!(TRANSFORM_HANDLE_SIZE <= 5.0, "old painted square was 9 px");
        assert!(TRANSFORM_ROTATE_RADIUS <= 3.0, "old painted dot was 5 px");
        assert!(TRANSFORM_CROSS_ARM <= 4.0, "old crosshair arm was 7 px");
        // Hit areas are deliberately larger than the painted handles.
        assert!(TRANSFORM_HANDLE_HIT > TRANSFORM_HANDLE_SIZE * 2.0);
    }

    #[test]
    fn transform_move_handle_is_hooked_to_the_pointer_until_release() {
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let values = TransformGizmoValues::from_node(&Node::new(
            1,
            NodeKind::Transform,
            "Transform1".into(),
            [0.0, 0.0],
        ));
        let shape = transform_shape(values, img_rect, Vec2::splat(1.0));
        let mut node = Node::new(1, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);
        let mut drag = TransformDrag {
            kind: TransformHandle::Move,
            origin: shape.center,
            pivot: shape.center,
            start: values,
            values,
            last_pointer_angle: 0.0,
        };
        // Each call states an absolute pointer position, not an incremental
        // delta: the centre must be exactly there, with no damping.
        for (dx, dy) in [(37.0, 19.0), (100.0, 50.0), (-24.0, 8.0)] {
            assert!(apply_transform_drag(
                &mut node,
                &mut drag,
                shape.center + Vec2::new(dx, dy),
                Vec2::splat(1.0),
                false,
                false,
                1,
                false,
            ));
            assert!((node.f("x") - dx).abs() < 1e-4, "x did not reach {dx}");
            assert!((node.f("y") - dy).abs() < 1e-4, "y did not reach {dy}");
        }
        // Ctrl/Cmd is the only opt-out from exact following.
        assert!(apply_transform_drag(
            &mut node,
            &mut drag,
            shape.center + Vec2::new(100.0, 100.0),
            Vec2::splat(1.0),
            false,
            true,
            1,
            false,
        ));
        assert!((node.f("x") - 30.0).abs() < 1e-4);
        assert!((node.f("y") - 30.0).abs() < 1e-3);
    }

    #[test]
    fn transform_scale_handle_reaches_the_pointer_without_compounding() {
        let img_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let values = TransformGizmoValues::from_node(&Node::new(
            1,
            NodeKind::Transform,
            "Transform1".into(),
            [0.0, 0.0],
        ));
        let shape = transform_shape(values, img_rect, Vec2::splat(1.0));
        let radius = transform_gizmo_radius(img_rect);
        let mut node = Node::new(1, NodeKind::Transform, "Transform1".into(), [0.0, 0.0]);
        let mut drag = TransformDrag {
            kind: TransformHandle::ScaleX,
            origin: shape.right,
            pivot: shape.center,
            start: values,
            values,
            last_pointer_angle: 0.0,
        };
        for factor in [1.5_f32, 2.0, 0.75] {
            assert!(apply_transform_drag(
                &mut node,
                &mut drag,
                shape.center + Vec2::new(radius * factor, 0.0),
                Vec2::splat(1.0),
                false,
                false,
                1,
                false,
            ));
            assert!(
                (node.f("scale_x") - factor).abs() < 1e-4,
                "scale did not reach {factor}, got {}",
                node.f("scale_x")
            );
        }
    }

    #[test]
    fn transform_focus_pins_the_fit_zoom_without_touching_user_zoom() {
        let mut st = ViewerState::default();
        assert!(st.fit);
        st.focus_transform(Some(7));
        assert_eq!(st.transform_focus, Some(7));
        assert!(st.transform_fit_pending);

        // The first frame computes Fit, then releases it. Later frames keep
        // the zoom and pan the user set.
        st.fit = false;
        st.transform_fit_pending = false;
        st.zoom = 0.75;
        st.pan = Vec2::new(12.0, -8.0);
        st.focus_transform(Some(7));
        assert_eq!(st.zoom, 0.75);
        assert_eq!(st.pan, Vec2::new(12.0, -8.0));
        assert!(!st.fit);
        assert!(!st.transform_fit_pending);

        st.fit = true;
        st.focus_transform(Some(9));
        assert_eq!(st.transform_focus, Some(9));
        assert!(st.transform_fit_pending);
        st.focus_transform(None);
        assert_eq!(st.transform_focus, None);
        assert!(!st.transform_fit_pending);
        assert!(st.transform_drag.is_none());
    }

    #[test]
    fn parameter_edit_pins_fit_without_touching_user_zoom() {
        let mut st = ViewerState::default();
        st.pin_fit_from_edit();
        assert!(st.fit_pin_pending);

        // The next viewer frame fits once, releases Fit, and later edits do
        // not move zoom or pan again.
        st.fit = false;
        st.fit_pin_pending = false;
        st.zoom = 0.75;
        st.pan = Vec2::new(12.0, -8.0);
        st.pin_fit_from_edit();
        assert!(!st.fit);
        assert!(!st.fit_pin_pending);
        assert_eq!(st.zoom, 0.75);
        assert_eq!(st.pan, Vec2::new(12.0, -8.0));
    }
}
