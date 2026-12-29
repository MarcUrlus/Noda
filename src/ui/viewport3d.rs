//! A dedicated 3D viewport for laying out cards and cameras.
//!
//! This is a layout and inspection tool, not a render. It draws the same scene
//! [`ScanlineRender`](crate::model::NodeKind) would rasterise, using egui meshes
//! instead of the software rasteriser, so the geometry you move is the geometry
//! that renders. The camera you orbit with is separate from any `Camera3D` in
//! the scene; *look through* switches the view to a real scene camera so you can
//! see what it frames.
//!
//! Two deliberate choices:
//!
//! * **Card textures are capped at 512 px.** A 4K plate uploaded per card would
//!   cost more than the whole rest of the frame. The viewport is for placement;
//!   the Viewer is where you judge pixels.
//! * **The grid is a fixed 20×20 square centred on the world origin.** One
//!   division is one world unit, so zooming reveals the same finite floor
//!   instead of resizing it under the objects.
//!
//! Everything here is plain maths over [`Mat4`] and [`Vec3`], so the projection
//! and picking helpers are unit-tested without an egui context.

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::Zeroable;
use egui::{Color32, PointerButton, Pos2, Rect, Sense, Stroke};

use crate::engine::scene::compile::{spot_cosines, spot_weight};
use crate::engine::scene::particle_system::{
    scene_vec3, CpuSimulator, EmitterConfig, Particle as SimParticle, ParticleSimulator,
    SNAPSHOT_INTERVAL,
};
use crate::engine::scene::{
    billboard_world_rotated, icon_mesh, light_world, motion_blur_world, sprite_world_emitter,
    transform_world, Camera, CompiledCamera,
    CompiledCard, CompiledEmitter, CompiledLight, CompiledModel, CompiledText, CompiledTransform,
    CompiledVolume, Displacement, IconKind, LightKind, Mat4, Projection, ScenePlan, Vec3, Vec4,
};
use crate::engine::{DisplayEncode, Image};
use crate::model::{Graph, Node, NodeId, NodeKind, Value};
use crate::ui::theme;

/// Longest side, in pixels, that a card texture is downsampled to.
const MAX_TEXTURE_SIZE: usize = 512;

/// Minimum control mesh used for the projected-plate overlay. It follows the
/// card's own subdivisions when they are denser, so a bent card samples the
/// projection on the same deformed surface the rasteriser will render.
const PROJECTION_PREVIEW_SUBDIV: usize = 16;

/// Divisions per side of the finite world grid.
const GRID_CELLS: i32 = 20;
/// One division is one world unit, so the grid spans -10..+10 on both axes.
pub const GRID_STEP: f32 = 1.0;
/// Half-width of the centred grid square.
const GRID_HALF: f32 = GRID_CELLS as f32 * GRID_STEP * 0.5;

/// Pitch limits, in degrees. Stopping short of the poles keeps `look_at`'s up
/// vector unambiguous and stops the orbit from flipping.
const PITCH_LIMIT: f32 = 89.0;

/// Longest side of an icon in world units before the node's own scale is
/// applied. The supplied OBJ meshes are Blender-scale (one to three units), so
/// they are normalised to this size to sit next to unit cards.
const ICON_WORLD_SIZE: f32 = 0.8;

/// Which navigation gesture the mouse buttons ask for. Left is reserved for
/// picking and gizmos, and the wheel always dollies, so only these two states
/// exist. Keeping the decision in a pure function lets the button mapping be
/// tested without an egui context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationGesture {
    None,
    Orbit,
    Pan,
}

/// Right-drag orbits, middle-drag pans. Middle wins if both are held, which
/// matches the usual DCC convention that the middle button is the pan tool.
pub fn navigation_gesture(secondary_down: bool, middle_down: bool) -> NavigationGesture {
    if middle_down {
        NavigationGesture::Pan
    } else if secondary_down {
        NavigationGesture::Orbit
    } else {
        NavigationGesture::None
    }
}

/// A camera derived from the orbit controls, or from a scene camera.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub eye: Vec3,
    pub view: Mat4,
    /// Half-width of the frustum at unit distance.
    pub tan_x: f32,
    /// Half-height of the frustum at unit distance.
    pub tan_y: f32,
    pub near: f32,
    /// Half-width and half-height of the frame in world units, when the view is
    /// orthographic. `None` for the orbit camera, which is always perspective.
    pub ortho: Option<(f32, f32)>,
}

impl View {
    /// Project a world point to normalised device coordinates in `[-1, 1]` with
    /// `+Y` up. `None` when the point is at or behind the near plane, where no
    /// finite projection exists.
    pub fn project(&self, p: Vec3) -> Option<[f32; 2]> {
        let v = self.view.transform_point(p);
        let depth = -v.z;
        if !(depth > self.near) {
            return None;
        }
        let ndc = match self.ortho {
            // Orthographic: the offset is not divided by depth, so a card keeps
            // its size wherever it sits.
            Some((half_w, half_h)) => [v.x / half_w, v.y / half_h],
            None => [v.x / depth / self.tan_x, v.y / depth / self.tan_y],
        };
        if ndc[0].is_finite() && ndc[1].is_finite() {
            Some(ndc)
        } else {
            None
        }
    }

    /// Map normalised device coordinates onto a screen rectangle, with `+Y` up
    /// in world space becoming `-Y` on screen.
    pub fn to_screen(&self, ndc: [f32; 2], rect: Rect) -> Pos2 {
        Pos2::new(
            rect.center().x + ndc[0] * rect.width() * 0.5,
            rect.center().y - ndc[1] * rect.height() * 0.5,
        )
    }

    /// Project straight to screen space, or `None` when the point is behind the
    /// camera.
    pub fn screen(&self, p: Vec3, rect: Rect) -> Option<Pos2> {
        self.project(p).map(|ndc| self.to_screen(ndc, rect))
    }

    /// World-space size of one screen pixel at the given depth. Used to keep
    /// line widths and handle sizes visually constant.
    pub fn pixel_at(&self, depth: f32, rect: Rect) -> f32 {
        let half_h = match self.ortho {
            Some((_, half_h)) => half_h,
            None => depth * self.tan_y,
        };
        2.0 * half_h / rect.height().max(1.0)
    }
}

/// Layout chosen from the 3D viewport's right-click menu. The Maya-style four
/// view arrangement is Top / Persp on the first row and Front / Side on the
/// second; two views are Top / Persp side by side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewLayout {
    Single,
    Two,
    Four,
}

/// One cell of a multi-view layout. Persp keeps the interactive orbit camera;
/// the orthographic cells share the same pivot and zoom distance. Cam looks
/// through a real `Camera3D`, which is how a solved camera is inspected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewPreset {
    Persp,
    Top,
    Front,
    Side,
    Cam,
}

/// Every preset offered by the 3D viewport's right-click menu, in menu order.
const VIEW_PRESETS: [ViewPreset; 5] = [
    ViewPreset::Persp,
    ViewPreset::Top,
    ViewPreset::Front,
    ViewPreset::Side,
    ViewPreset::Cam,
];

/// Axis space used by the transform gizmo. Local follows the object's own
/// world orientation; Global uses the scene's X/Y/Z axes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransformSpace {
    Global,
    Local,
}

/// One triangulated camera-solve point, linked back to its authored tracker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolvePointMarker {
    pub world: Vec3,
    pub track: usize,
    pub node: Option<NodeId>,
    pub point: Option<usize>,
}

/// Persistent viewport state.
pub struct Viewport3D {
    /// Orbit pivot.
    pub target: Vec3,
    /// Distance from the pivot.
    pub distance: f32,
    /// Orbit angle around `+Y`, in degrees.
    pub yaw_deg: f32,
    /// Elevation above the ground plane, in degrees.
    pub pitch_deg: f32,
    /// Vertical field of view of the editing camera, in degrees.
    pub fov_y_deg: f32,
    pub show_grid: bool,
    /// Wireframe is the default display. Fill adds the textured/shaded pass
    /// underneath the wire rather than replacing it.
    pub show_filled: bool,
    pub show_frustums: bool,
    /// Draw camera and light icons from the embedded OBJ meshes.
    pub show_icons: bool,
    /// Triangulated 3D Camera Tracker points shown in the viewport.
    pub solve_points: Vec<SolvePointMarker>,
    pub show_solve_points: bool,
    pub show_solve_point_labels: bool,
    /// Gizmo axis space: object-local or scene-global.
    transform_space: TransformSpace,
    /// 3D Card objects show their IMG plate in the viewport; other objects
    /// remain wireframe-only unless Fill is enabled.
    pub show_card_textures: bool,
    /// Apply the scene's 3D Light objects to textured and filled surfaces.
    /// The wireframe stays untinted so objects remain readable while editing.
    pub show_lighting: bool,
    /// Sample the active 3D Projector plate onto the cards in the viewport.
    /// This is a placement preview, not a replacement for ScanlineRender.
    pub show_projection: bool,
    /// Right-click multi-view layout.
    pub layout: ViewLayout,
    /// Per-pane preset chosen from the right-click menu. `None` keeps the
    /// layout's default, so switching layouts still restores Top/Persp/etc.
    pane_overrides: [Option<ViewPreset>; 4],
    /// Render through this scene camera instead of the orbit camera.
    pub look_through: Option<NodeId>,
    /// Object picked in the viewport.
    pub selected: Option<NodeId>,
    /// The handle being dragged, if any.
    drag: Option<GizmoDrag>,
    /// Which cell owns an active gizmo drag, so pointer coordinates are
    /// projected with the same camera that started the drag.
    drag_view: Option<ViewPreset>,
    textures: HashMap<(NodeId, i32), egui::TextureHandle>,
    /// Camera backdrop plates, keyed by (camera node, path). `None` records a
    /// failed decode so a missing file does not retry on every repaint.
    bg_textures: HashMap<(NodeId, String), Option<egui::TextureHandle>>,
    /// Snapshot cache shared by the viewport particle preview and picker.
    particle_cpu: CpuSimulator,
    particle_config: Option<EmitterConfig>,
}

impl Viewport3D {
    /// True while a transform gizmo owns the pointer.
    ///
    /// The app uses this to defer Viewer work until the gesture ends. The
    /// 3D pane already redraws the moved object itself, so rebuilding the 2D
    /// image and thumbnails on every pointer move only stalls the gizmo.
    pub fn is_interacting(&self) -> bool {
        self.drag.is_some()
    }

    /// Replace the displayed point cloud and make it visible. An empty solve
    /// hides the overlay instead of leaving stale points from an earlier solve.
    pub fn set_solve_points(&mut self, points: Vec<SolvePointMarker>) {
        self.show_solve_points = !points.is_empty();
        self.solve_points = points;
    }

    /// Drop points from a solve that belonged to a previously open project.
    pub fn clear_solve_points(&mut self) {
        self.set_solve_points(Vec::new());
    }

    /// Move the orbit pivot to the point cloud and back off far enough to see
    /// all of it. Used after a solve so the result is not off screen.
    pub fn frame_solve_points(&mut self) {
        if self.solve_points.is_empty() {
            return;
        }
        let count = self.solve_points.len() as f32;
        let centre = self
            .solve_points
            .iter()
            .fold(Vec3::ZERO, |sum, marker| sum + marker.world)
            * (1.0 / count);
        let radius = self
            .solve_points
            .iter()
            .map(|marker| (marker.world - centre).length())
            .fold(0.0f32, f32::max)
            .max(0.5);
        self.target = centre;
        self.distance = (radius * 2.5).clamp(0.5, 1.0e6);
    }
}

/// One axis handle of the transform gizmo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Translate(usize),
    Rotate(usize),
    /// Uniform scale, available on both cards and Transform 3D nodes.
    Scale,
    /// Per-axis scale, offered by Transform 3D.
    ScaleAxis(usize),
}

/// What the gizmo edits. Cards keep their width/height; a Transform 3D and a
/// 3D Model write per-axis scale knobs; cameras and lights have one uniform
/// Scale knob. A picked camera is edited directly, while a picked Transform 3D
/// edits the rig that owns the camera connected to its Input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GizmoTarget {
    Card,
    Transform,
    UniformObject,
    AxesObject,
}

impl GizmoTarget {
    fn has_axis_scale(self) -> bool {
        matches!(self, GizmoTarget::Transform | GizmoTarget::AxesObject)
    }
}

/// Everything a gizmo needs from a compiled scene object, independent of
/// whether it came from a card or a Transform 3D.
struct GizmoFrame {
    node: NodeId,
    pivot: Vec3,
    /// Parent space: translate and rotate knobs act in the parent's axes.
    parent: Mat4,
    /// Full object world matrix, used for Local gizmo axes.
    world: Mat4,
    target: GizmoTarget,
    /// Scale handles are hidden and inert while the node's lock is on.
    scale_locked: bool,
}

/// State captured when a gizmo drag begins. Every frame of the drag is applied
/// against these starting values, so the edit is absolute rather than
/// accumulating rounding error.
#[derive(Clone, Debug)]
struct GizmoDrag {
    node: NodeId,
    handle: Handle,
    pivot: Vec3,
    /// World-space direction of the dragged axis.
    axis: Vec3,
    /// The same direction in the parent space used by the node knobs.
    parent_axis: Vec3,
    /// `translate_x/y/z` when the drag began.
    start_translate: [f32; 3],
    /// `rotate_x/y/z` when the drag began.
    start_rotate: [f32; 3],
    /// `width`, `height` when the drag began.
    start_size: [f32; 2],
    /// `scale_z` when the drag began; the 3D Card depth axis.
    start_card_depth: f32,
    /// `scale_x/y/z` when the drag began.
    start_scale: [f32; 3],
    /// The single `scale` knob used by cameras and lights.
    start_uniform_scale: f32,
    target: GizmoTarget,
    /// Angle of the previous rotation sample. Rotations accumulate from the
    /// per-frame delta, so crossing the pivot or the ±180° seam cannot jump.
    last_angle: f32,
    /// Degrees accumulated since the drag began.
    accum_degrees: f32,
    /// Pointer distance from the pivot at the start of a scale.
    start_radius: f32,
    /// Pixels travelled along the axis, for a translation.
    accum: f32,
}

impl Default for Viewport3D {
    fn default() -> Viewport3D {
        Viewport3D {
            target: Vec3::ZERO,
            distance: 12.0,
            yaw_deg: 35.0,
            pitch_deg: 20.0,
            fov_y_deg: 40.0,
            show_grid: true,
            show_filled: false,
            show_frustums: true,
            show_icons: true,
            solve_points: Vec::new(),
            show_solve_points: false,
            show_solve_point_labels: false,
            transform_space: TransformSpace::Local,
            show_card_textures: true,
            show_lighting: true,
            show_projection: true,
            layout: ViewLayout::Single,
            pane_overrides: [None; 4],
            look_through: None,
            selected: None,
            drag: None,
            drag_view: None,
            textures: HashMap::new(),
            bg_textures: HashMap::new(),
            particle_cpu: CpuSimulator::with_interval(SNAPSHOT_INTERVAL),
            particle_config: None,
        }
    }
}

impl Viewport3D {
    /// Frame the whole scene: centre on the cards and back off far enough that
    /// all of them fit.
    pub fn frame(&mut self, plan: &ScenePlan) {
        if plan.cards.is_empty() && plan.texts.is_empty() {
            self.target = Vec3::ZERO;
            self.distance = 12.0;
            return;
        }
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for card in &plan.cards {
            let (grid, _, _) = card_grid_world(card);
            for p in grid {
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
        // Mesh text has no card grid, so it contributes its mesh bounds.
        for text in &plan.texts {
            let Some((min, max)) = text.mesh.bounds() else { continue };
            for corner in [
                Vec3::new(min.x, min.y, min.z),
                Vec3::new(max.x, min.y, min.z),
                Vec3::new(min.x, max.y, min.z),
                Vec3::new(max.x, max.y, min.z),
                Vec3::new(min.x, min.y, max.z),
                Vec3::new(max.x, min.y, max.z),
                Vec3::new(min.x, max.y, max.z),
                Vec3::new(max.x, max.y, max.z),
            ] {
                let p = text.world.transform_point(corner);
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
        if !lo.x.is_finite() || !hi.x.is_finite() {
            self.target = Vec3::ZERO;
            self.distance = 12.0;
            return;
        }
        self.target = (lo + hi) * 0.5;
        let radius = ((hi - lo) * 0.5).length().max(0.5);
        // Fit the sphere in the vertical field of view, with a little margin.
        let half = (self.fov_y_deg.max(5.0) * 0.5).to_radians();
        self.distance = (radius / half.tan()) * 1.4;
    }

    /// The orbit camera for a given aspect ratio.
    pub fn orbit_view(&self, aspect: f32) -> View {
        let aspect = if aspect.is_finite() && aspect > 1e-3 { aspect } else { 1.0 };
        let yaw = self.yaw_deg.to_radians();
        let pitch = self.pitch_deg.clamp(-PITCH_LIMIT, PITCH_LIMIT).to_radians();
        let (sp, cp) = pitch.sin_cos();
        let (sy, cy) = yaw.sin_cos();
        let offset = Vec3::new(cp * sy, sp, cp * cy);
        let eye = self.target + offset * self.distance.max(1e-3);
        let tan_y = (self.fov_y_deg.clamp(1.0, 179.0) * 0.5).to_radians().tan();
        View {
            eye,
            view: Mat4::look_at(eye, self.target, Vec3::Y),
            tan_x: tan_y * aspect,
            tan_y,
            near: (self.distance * 0.005).clamp(1e-4, 10.0),
            ortho: None,
        }
    }

    /// A scene camera as a viewport camera, or `None` when it is not in the plan.
    pub fn camera_view(&self, plan: &ScenePlan, aspect: f32) -> Option<View> {
        let id = self.look_through?;
        let cam = plan.cameras.iter().find(|c| c.node == id)?;
        Some(view_from_camera(&cam.camera, aspect))
    }

    /// The camera the viewport is currently drawing through.
    pub fn view(&self, plan: &ScenePlan, aspect: f32) -> View {
        self.camera_view(plan, aspect)
            .unwrap_or_else(|| self.orbit_view(aspect))
    }

    /// Preset drawn by one pane: the explicit right-click choice when there is
    /// one, otherwise the layout default.
    fn preset_for_pane(&self, pane: u8) -> ViewPreset {
        self.pane_overrides[pane.min(3) as usize]
            .unwrap_or_else(|| self.layout.preset_for_pane(pane))
    }

    /// Remember a right-click preset choice for one pane. Changing the layout
    /// clears these overrides so Top/Persp/Front/Side defaults come back.
    pub fn set_pane_preset(&mut self, pane: u8, preset: ViewPreset) {
        self.pane_overrides[pane.min(3) as usize] = Some(preset);
    }

    /// Change the shared 1/2/4-pane layout. Per-pane view presets reset so the
    /// new arrangement starts from its canonical Top/Persp/Front/Side cells.
    pub fn set_layout(&mut self, layout: ViewLayout) {
        if self.layout != layout {
            self.layout = layout;
            self.pane_overrides = [None; 4];
        }
    }

    /// CAM preset: look through the chosen `Camera3D`, or the first camera in
    /// the compiled scene so a freshly solved camera is usable immediately.
    /// With no camera at all it falls back to the orbit view.
    fn cam_view(&self, plan: &ScenePlan, aspect: f32) -> View {
        self.camera_view(plan, aspect)
            .or_else(|| {
                plan.cameras
                    .first()
                    .map(|cam| view_from_camera(&cam.camera, aspect))
            })
            .unwrap_or_else(|| self.orbit_view(aspect))
    }

    /// True when a preset draws through a real camera, so the editing grid
    /// must not be painted over the shot.
    fn through_camera(&self, preset: ViewPreset, plan: &ScenePlan) -> bool {
        match preset {
            // With no camera the CAM preset falls back to orbit, so the
            // editing grid must stay visible in that case.
            ViewPreset::Cam => !plan.cameras.is_empty(),
            ViewPreset::Persp => self.camera_view(plan, 1.0).is_some(),
            _ => false,
        }
    }

    /// Camera for one cell of a multi-view layout. The orthographic cells are
    /// derived from the shared pivot, zoom distance and vertical field of view,
    /// so wheel zoom and Frame affect every cell consistently.
    fn preset_view(&self, plan: &ScenePlan, preset: ViewPreset, aspect: f32) -> View {
        match preset {
            ViewPreset::Persp => return self.view(plan, aspect),
            ViewPreset::Cam => return self.cam_view(plan, aspect),
            _ => {}
        }
        let distance = self.distance.max(1e-3);
        let (eye, up) = match preset {
            ViewPreset::Top => (self.target + Vec3::Y * distance, Vec3::Z),
            ViewPreset::Front => (self.target + Vec3::Z * distance, Vec3::Y),
            ViewPreset::Side => (self.target + Vec3::X * distance, Vec3::Y),
            ViewPreset::Persp | ViewPreset::Cam => unreachable!(),
        };
        let half_h = distance * (self.fov_y_deg.clamp(1.0, 179.0) * 0.5).to_radians().tan();
        View {
            eye,
            view: Mat4::look_at(eye, self.target, up),
            tan_x: 0.0,
            tan_y: 0.0,
            near: (distance * 0.001).clamp(1e-4, 10.0),
            ortho: Some((half_h * aspect.max(1e-3), half_h.max(1e-4))),
        }
    }
}

impl ViewLayout {
    /// Number of independent panes in the Viewer area.
    pub fn count(self) -> usize {
        match self {
            ViewLayout::Single => 1,
            ViewLayout::Two => 2,
            ViewLayout::Four => 4,
        }
    }

    /// Default 3D camera for a pane. Two panes reuse the top row of the
    /// Maya-style reference; four panes reproduce Top / Persp / Front / Side.
    /// A pane switched to Viewer simply ignores this.
    fn preset_for_pane(self, pane: u8) -> ViewPreset {
        match self.count() {
            1 => ViewPreset::Persp,
            2 => {
                if pane == 0 { ViewPreset::Top } else { ViewPreset::Persp }
            }
            _ => match pane.min(3) {
                0 => ViewPreset::Top,
                1 => ViewPreset::Persp,
                2 => ViewPreset::Front,
                _ => ViewPreset::Side,
            },
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ViewLayout::Single => "1 view",
            ViewLayout::Two => "2 views",
            ViewLayout::Four => "4 views",
        }
    }

    pub const ALL: [ViewLayout; 3] = [ViewLayout::Single, ViewLayout::Two, ViewLayout::Four];
}

impl ViewPreset {
    fn label(self) -> &'static str {
        match self {
            ViewPreset::Persp => "persp",
            ViewPreset::Top => "top -Y",
            ViewPreset::Front => "front -Z",
            ViewPreset::Side => "side -X",
            ViewPreset::Cam => "cam",
        }
    }
}

/// Build a viewport camera from a real `Camera3D` lens.
pub fn view_from_camera(cam: &Camera, aspect: f32) -> View {
    let aspect = if aspect.is_finite() && aspect > 1e-3 { aspect } else { 1.0 };
    let near = cam.near.max(1e-4);
    let eye = cam.position();
    let view = cam.view();
    match cam.projection {
        crate::engine::scene::Projection::Orthographic => {
            let half_h = cam.ortho_height.max(1e-4) * 0.5;
            View { eye, view, tan_x: 0.0, tan_y: 0.0, near, ortho: Some((half_h * aspect, half_h)) }
        }
        _ => View {
            eye,
            view,
            tan_x: (cam.fov_x_deg() * 0.5).to_radians().tan(),
            tan_y: (cam.fov_y_deg(aspect) * 0.5).to_radians().tan(),
            near,
            ortho: None,
        },
    }
}

/// The four corners of the unit card quad, counter-clockwise seen from `+Z`.
pub fn unit_quad_corners() -> [Vec3; 4] {
    [
        Vec3::new(-0.5, -0.5, 0.0),
        Vec3::new(0.5, -0.5, 0.0),
        Vec3::new(0.5, 0.5, 0.0),
        Vec3::new(-0.5, 0.5, 0.0),
    ]
}

/// Texture coordinates for the four card corners, in the same order as
/// [`unit_quad_corners`]. egui's UV origin is the top-left of the image and the
/// card's is the bottom-left, so `v` is flipped here.
pub const QUAD_UVS: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];

/// World-space control mesh of one card, row-major from bottom-left.
///
/// This is the viewport counterpart of the rasteriser's Bend path: the same
/// `Bend::grid` result is transformed by the same card matrix, so the
/// wireframe, the fill, picking and the frame-to-scene bounds all agree with a
/// ScanlineRender output.
fn card_grid_world(card: &CompiledCard) -> (Vec<Vec3>, usize, usize) {
    card_grid_world_with(card, card.subdiv_x, card.subdiv_y)
}

/// Same surface as `card_grid_world`, at a chosen mesh density. The projection
/// preview uses at least `PROJECTION_PREVIEW_SUBDIV` so a 1×1 card still shows
/// a recognisable projected image instead of a single averaged colour.
fn card_grid_world_with(card: &CompiledCard, subdiv_x: usize, subdiv_y: usize) -> (Vec<Vec3>, usize, usize) {
    let nx = subdiv_x.max(1);
    let ny = subdiv_y.max(1);
    let grid = card.bend.grid(nx, ny);
    let world = grid
        .into_iter()
        .map(|p| card.world.transform_point(p))
        .collect();
    (world, nx, ny)
}

/// World point -> egui UV on a projector plate. The maths mirrors the CPU
/// rasteriser's `PreparedProjector::sample`: clip, perspective divide, depth
/// test and frame test. The returned Y is already flipped for egui's top-left
/// texture space.
fn projector_plate_uv(
    view_proj: &Mat4,
    world: Vec3,
    perspective: bool,
) -> Option<Pos2> {
    let clip = view_proj.transform_homogeneous(Vec4::point(world));
    if perspective && clip.w <= 1.0e-6 {
        return None;
    }
    let ndc = clip.to_cartesian()?;
    if !(-1.0..=1.0).contains(&ndc.z) {
        return None;
    }
    let u = (ndc.x + 1.0) * 0.5;
    let v = (ndc.y + 1.0) * 0.5;
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    Some(Pos2::new(u, 1.0 - v))
}

/// Colour of one axis line.
fn axis_colour(axis: usize) -> Color32 {
    match axis {
        0 => Color32::RED,
        1 => Color32::GREEN,
        _ => Color32::BLUE,
    }
}

/// Nearest card under `pointer`, using the projected quad. Cards are tested
/// front to back so an overlapping card in front wins.
pub fn pick_card(plan: &ScenePlan, view: &View, rect: Rect, pointer: Pos2) -> Option<NodeId> {
    let mut best: Option<(f32, NodeId)> = None;
    for card in &plan.cards {
        let (grid, nx, ny) = card_grid_world(card);
        let stride = nx + 1;
        for j in 0..ny {
            for i in 0..nx {
                let a = j * stride + i;
                let b = a + 1;
                let c = b + stride;
                let d = a + stride;
                let mut screen = [Pos2::ZERO; 4];
                let mut depth = 0.0f32;
                let mut ok = true;
                for (k, index) in [a, b, c, d].iter().enumerate() {
                    let world = grid[*index];
                    depth += -view.view.transform_point(world).z;
                    match view.screen(world, rect) {
                        Some(p) => screen[k] = p,
                        None => {
                            ok = false;
                            break;
                        }
                    }
                }
                if !ok || !point_in_quad(&screen, pointer) {
                    continue;
                }
                let depth = depth * 0.25;
                if best.map_or(true, |(d, _)| depth < d) {
                    best = Some((depth, card.node));
                }
            }
        }
    }
    best.map(|(_, id)| id)
}

/// Convex quad containment test using the sign of each edge cross product.
pub fn point_in_quad(quad: &[Pos2; 4], p: Pos2) -> bool {
    let mut positive = false;
    let mut negative = false;
    for i in 0..4 {
        let a = quad[i];
        let b = quad[(i + 1) % 4];
        let cross = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        if cross > 1e-6 {
            positive = true;
        } else if cross < -1e-6 {
            negative = true;
        }
        if positive && negative {
            return false;
        }
    }
    true
}

/// Everything the viewport needs to draw one frame, prepared by the app so the
/// viewport never touches the renderer.
pub struct SceneFrame<'a> {
    pub plan: &'a ScenePlan,
    /// The graph with keys and expressions resolved at `frame`. Gizmo frames
    /// read this so handles follow the animated object, while edits still go
    /// back to the authored graph owned by the app.
    pub eval_graph: &'a Graph,
    /// Card textures, keyed by the node feeding the card's IMG socket.
    pub textures: &'a HashMap<NodeId, Arc<Image>>,
    pub frame: i32,
    /// Project FPS, used to replay deterministic particle emitters.
    pub fps: f32,
    /// Aspect ratio used for camera frustums.
    pub aspect: f32,
    pub encode: &'a DisplayEncode,
}

/// Draw the viewport. Returns the picked node, whether the viewer image needs
/// rebuilding, and whether a gizmo drag is active or just ended. Gizmo frames
/// mutate the graph, but the 3D view already shows that mutation directly, so
/// the caller defers the expensive viewer rebuild until the drag is released.
/// `pane` salts egui widget ids when several viewports are on screen at once.
pub fn show(
    state: &mut Viewport3D,
    ui: &mut egui::Ui,
    graph: &mut Graph,
    scene: &SceneFrame<'_>,
    ctx: &egui::Context,
    pane: u8,
    auto_key: bool,
) -> (Option<NodeId>, bool, bool, bool) {
    toolbar(state, ui, graph, scene, pane, auto_key);

    let rect = ui.available_rect_before_wrap();
    if !rect.is_positive() {
        return (None, false, false, false);
    }
    let gizmo_was_active = state.drag.is_some();
    let response = ui.allocate_rect(rect, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(24, 26, 30));

    // The right-click menu lives on the 3D viewport itself. The first section
    // picks this pane's view (including CAM, which looks through a real
    // camera); the second still chooses how many panes the app draws.
    let current_preset = state.preset_for_pane(pane);
    response.context_menu(|ui| {
        ui.set_min_width(160.0);
        ui.label(egui::RichText::new("View").weak().small());
        for preset in VIEW_PRESETS {
            if ui
                .selectable_label(current_preset == preset, preset.label())
                .clicked()
            {
                state.set_pane_preset(pane, preset);
                ui.close_menu();
            }
        }
        ui.separator();
        ui.label(egui::RichText::new("Layout").weak().small());
        for layout in ViewLayout::ALL {
            if ui
                .selectable_label(state.layout == layout, layout.label())
                .clicked()
            {
                state.set_layout(layout);
                ui.close_menu();
            }
        }
    });

    // Orbit, pan and dolly. Right-drag orbits and middle-drag pans; the left
    // button is left free for picking and gizmos, and navigation is suppressed
    // while a gizmo handle owns the drag. egui only reports `drag_delta` for
    // the primary button, so the raw pointer delta is used for the other two.
    let aspect = rect.width() / rect.height().max(1.0);
    let (gesture, pointer_delta) = ui.input(|i| {
        (
            navigation_gesture(
                i.pointer.button_down(PointerButton::Secondary),
                i.pointer.button_down(PointerButton::Middle),
            ),
            i.pointer.delta(),
        )
    });
    if response.hovered() && gesture != NavigationGesture::None && state.drag.is_none() {
        if gesture == NavigationGesture::Pan {
            let view = state.view(scene.plan, aspect);
            let scale = 2.0 * state.distance * view.tan_y / rect.height().max(1.0);
            let (right, up, _) = axes(&view);
            state.target += right * (-pointer_delta.x * scale) + up * (pointer_delta.y * scale);
        } else {
            state.yaw_deg -= pointer_delta.x * 0.4;
            state.pitch_deg =
                (state.pitch_deg + pointer_delta.y * 0.4).clamp(-PITCH_LIMIT, PITCH_LIMIT);
        }
    }
    if response.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll.abs() > 0.0 {
            state.distance = (state.distance * 0.9f32.powf(scroll / 50.0)).clamp(0.05, 1.0e6);
        }
    }
    if response.drag_stopped() || !response.dragged() {
        state.drag = None;
        state.drag_view = None;
    }

    let pointer = ui.input(|i| i.pointer.interact_pos());
    // The app owns the 1/2/4 pane grid. This call draws exactly one pane,
    // using that pane's right-click preset when one was chosen.
    let preset = state.preset_for_pane(pane);
    // Camera backdrops are drawing aids attached to a lens, not scene objects:
    // they go down first so every card, grid line and gizmo stays visible on
    // top, and they are never offered to picking.
    draw_camera_backdrops(state, &painter, scene, ctx, rect, preset);
    let (picked, changed) = draw_subview(
        state,
        graph,
        scene,
        ctx,
        &painter,
        rect,
        preset,
        &response,
        pointer,
        auto_key,
    );
    let gizmo_active = state.drag.is_some();
    let gizmo_ended = gizmo_was_active && !gizmo_active;
    let dirty = changed && !gizmo_active;
    if let Some(id) = picked {
        state.selected = Some(id);
        return (Some(id), dirty, gizmo_active, gizmo_ended);
    }

    if scene.plan.cards.is_empty() && scene.plan.models.is_empty() && scene.plan.texts.is_empty() {
        let text = if scene.plan.cameras.is_empty() {
            "No 3D nodes — add a 3D Card and a 3D Camera, then wire them into a Scanline Render"
        } else {
            "No cards in this scene"
        };
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(13.0),
            Color32::from_gray(140),
        );
    }
    (None, dirty, gizmo_active, gizmo_ended)
}

/// Draw and interact with one cell of a 1/2/4 view layout.
#[allow(clippy::too_many_arguments)]
fn draw_subview(
    state: &mut Viewport3D,
    graph: &mut Graph,
    scene: &SceneFrame<'_>,
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    preset: ViewPreset,
    response: &egui::Response,
    pointer: Option<Pos2>,
    auto_key: bool,
) -> (Option<NodeId>, bool) {
    let aspect = rect.width() / rect.height().max(1.0);
    let view = state.preset_view(scene.plan, preset, aspect);
    let inside = pointer.map_or(false, |p| rect.contains(p));

    if state.show_grid && !state.through_camera(preset, scene.plan) {
        draw_grid(painter, &view, rect, preset);
    }
    if state.show_frustums {
        for cam in &scene.plan.cameras {
            draw_frustum(painter, &view, rect, &cam.camera, scene.aspect);
        }
        for projector in &scene.plan.projectors {
            draw_frustum(painter, &view, rect, &projector.camera, scene.aspect);
        }
    }
    draw_solve_points(state, painter, &view, rect);
    draw_cards(state, painter, &view, rect, scene, ctx);
    draw_particles(state, painter, &view, rect, scene, ctx);
    if state.show_icons {
        draw_icons(painter, &view, rect, scene.plan, state.show_filled);
    }
    draw_models(state, painter, &view, rect, scene, ctx);
    draw_texts(state, painter, &view, rect, scene, ctx);
    draw_transform_markers(painter, &view, rect, scene.plan, state.selected);

    // Pick before drawing the handles so a left-click shows the new object's
    // gizmo in the same frame. A click on an existing handle must not select
    // whatever happens to sit behind it.
    let previous_frame =
        state
            .selected
            .and_then(|id| gizmo_frame_for(scene.plan, scene.eval_graph, id));
    let mut click_pick = None;
    if response.clicked() && inside && state.drag.is_none() {
        if let Some(p) = pointer {
            let over_gizmo = previous_frame
                .as_ref()
                .map_or(false, |f| hit_gizmo_frame(&view, rect, f, p, state.transform_space).is_some());
            if !over_gizmo {
                let hit = pick_card(scene.plan, &view, rect, p)
                    .or_else(|| pick_particles(state, scene.plan, &view, rect, p, scene.frame, scene.fps))
                    .or_else(|| {
                        pick_model(scene.plan, &view, rect, p, scene.textures, scene.frame, scene.fps)
                    })
                    .or_else(|| pick_text(scene.plan, &view, rect, p))
                    .or_else(|| pick_icon(scene.plan, &view, rect, p))
                    .or_else(|| pick_transform(scene.plan, &view, rect, p));
                if let Some(id) = hit {
                    state.selected = Some(id);
                    click_pick = Some(id);
                }
            }
        }
    }

    // Every picked object kind resolves to a gizmo: cards, models, lights and
    // cameras edit their own knobs; Transform 3D edits the rig below it.
    let gizmo_frame =
        state
            .selected
            .and_then(|id| gizmo_frame_for(scene.plan, scene.eval_graph, id));
    if let Some(frame) = gizmo_frame.as_ref() {
        draw_gizmo_frame(
            painter,
            &view,
            rect,
            frame,
            state.drag.as_ref().map(|d| d.handle),
            state.transform_space,
        );
    }

    let mut changed = false;
    if response.drag_started() && inside && state.drag.is_none() {
        if let (Some(frame), Some(p)) = (gizmo_frame.as_ref(), pointer) {
            if let Some(handle) = hit_gizmo_frame(&view, rect, frame, p, state.transform_space) {
                state.drag = Some(begin_drag_frame(
                    scene.eval_graph,
                    &view,
                    rect,
                    frame,
                    handle,
                    p,
                    state.transform_space,
                ));
                state.drag_view = Some(preset);
            }
        }
    }
    if state.drag.is_some() && state.drag_view == Some(preset) && response.dragged() {
        if let Some(p) = pointer {
            let fine = ctx.input(|i| i.modifiers.shift);
            changed |= apply_drag_frame_keyed(
                state,
                graph,
                &view,
                rect,
                p,
                response.drag_delta(),
                scene.frame,
                auto_key,
                fine,
            );
        }
    }

    if state.layout != ViewLayout::Single {
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, Color32::from_gray(42)));
        painter.text(
            Pos2::new(rect.min.x + 6.0, rect.min.y + 4.0),
            egui::Align2::LEFT_TOP,
            preset.label(),
            egui::FontId::proportional(11.0),
            Color32::from_gray(165),
        );
        draw_axis_triad(painter, &view, rect);
    }
    (click_pick, changed)
}

/// `(right, up, forward)` of a view, in world space.
fn axes(view: &View) -> (Vec3, Vec3, Vec3) {
    let inv = view.view.inverse();
    (
        inv.transform_vector(Vec3::X).normalized(),
        inv.transform_vector(Vec3::Y).normalized(),
        inv.transform_vector(-Vec3::Z).normalized(),
    )
}

/// Draw the triangulated point cloud over the 3D scene.
fn draw_solve_points(state: &Viewport3D, painter: &egui::Painter, view: &View, rect: Rect) {
    if !state.show_solve_points {
        return;
    }
    for marker in &state.solve_points {
        let Some(screen) = view.screen(marker.world, rect) else {
            continue;
        };
        if !rect.contains(screen) {
            continue;
        }
        painter.circle_filled(screen, 3.0, Color32::from_rgb(110, 224, 255));
        painter.circle_stroke(
            screen,
            4.0,
            Stroke::new(1.0_f32, Color32::from_rgb(12, 36, 48)),
        );
        if state.show_solve_point_labels {
            let label = match (marker.node, marker.point) {
                (Some(node), Some(point)) => format!("T{} · P{node}:{point}", marker.track),
                _ => format!("T{}", marker.track),
            };
            painter.text(
                screen + egui::vec2(6.0, -6.0),
                egui::Align2::LEFT_BOTTOM,
                label,
                egui::FontId::proportional(9.0),
                Color32::from_rgb(180, 240, 255),
            );
        }
    }
}

/// Small Maya-style axis indicator in the lower-left of a view cell.
fn draw_axis_triad(painter: &egui::Painter, view: &View, rect: Rect) {
    let origin = Pos2::new(rect.min.x + 18.0, rect.max.y - 18.0);
    let (right, up, _) = axes(view);
    for (axis, colour) in [
        (Vec3::X, axis_colour(0)),
        (Vec3::Y, axis_colour(1)),
        (Vec3::Z, axis_colour(2)),
    ] {
        let dir = egui::vec2(axis.dot(right), -axis.dot(up));
        if dir.length_sq() < 1e-6 {
            continue;
        }
        let end = Pos2::new(origin.x + dir.x * 12.0, origin.y + dir.y * 12.0);
        painter.line_segment([origin, end], Stroke::new(1.4_f32, colour));
    }
}

/// Object kinds whose Scale drawer carries the persistent lock switch. The
/// same switch is offered in the 3D toolbar so the gizmo state is visible where
/// it is used.
fn node_has_scale_lock(kind: NodeKind) -> bool {
    matches!(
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

fn toolbar(
    state: &mut Viewport3D,
    ui: &mut egui::Ui,
    graph: &mut Graph,
    scene: &SceneFrame<'_>,
    pane: u8,
    auto_key: bool,
) {
    // The pane grid gives each view an exact rectangle. Wrap the controls so
    // a narrow pane never pushes the next pane out of its share of the area.
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("Frame").on_hover_text("Frame the whole scene (F)").clicked() {
            state.frame(scene.plan);
        }
        if ui.small_button("Reset").clicked() {
            *state = Viewport3D {
                selected: state.selected,
                solve_points: state.solve_points.clone(),
                show_solve_points: state.show_solve_points,
                show_solve_point_labels: state.show_solve_point_labels,
                show_lighting: state.show_lighting,
                ..Viewport3D::default()
            };
        }
        ui.separator();
        ui.checkbox(&mut state.show_grid, "Grid");
        ui.checkbox(&mut state.show_filled, "Fill");
        ui.checkbox(&mut state.show_card_textures, "Textured")
            .on_hover_text("Show 3D Card, 3D Text and model colour plates under the wireframe");
        ui.checkbox(&mut state.show_lighting, "Lit")
            .on_hover_text("Apply the scene's 3D Light objects to the textured and filled preview");
        ui.checkbox(&mut state.show_projection, "Projection")
            .on_hover_text("Preview the active 3D Projector plate directly on the cards");
        ui.checkbox(&mut state.show_frustums, "Cameras");
        ui.checkbox(&mut state.show_icons, "Icons");
        if let Some(id) = state.selected {
            if let Some(node) = graph.node(id) {
                let lock_present =
                    node_has_scale_lock(node.kind) && node.param("lock_scale").is_some();
                let mut locked = node.b("lock_scale");
                let uniform_present = matches!(node.kind, NodeKind::Model3D | NodeKind::Card3D)
                    && node.param("uniform_scale").is_some();
                let mut uniform = node.b("uniform_scale");
                let card_kind = node.kind == NodeKind::Card3D;
                if lock_present {
                    if ui
                        .checkbox(&mut locked, "Lock Scale")
                        .on_hover_text(
                            "Lock the selected object's scale slider and gizmo. \
                             Number fields stay editable.",
                        )
                        .changed()
                    {
                        if let Some(p) = graph.node_mut(id).and_then(|n| n.param_mut("lock_scale")) {
                            p.value = Value::Bool(locked);
                        }
                    }
                }
                if uniform_present {
                    let help = if card_kind {
                        "Link Width, Height and Scale Z. Dragging the card scale handle scales all three together."
                    } else {
                        "Link Scale X, Y and Z. Changing one axis or dragging one axis handle \
                         scales all three together."
                    };
                    if ui
                        .checkbox(&mut uniform, "Uniform Scale")
                        .on_hover_text(help)
                        .changed()
                    {
                        if let Some(p) = graph
                            .node_mut(id)
                            .and_then(|n| n.param_mut("uniform_scale"))
                        {
                            p.value = Value::Bool(uniform);
                        }
                    }
                }
            }
        }
        if !state.solve_points.is_empty() {
            ui.checkbox(&mut state.show_solve_points, "Track Points")
                .on_hover_text("Show the triangulated 3D Camera Tracker point cloud");
            ui.checkbox(&mut state.show_solve_point_labels, "Point IDs")
                .on_hover_text("Label each point with its solver track and source tracker point");
        }
        ui.separator();
        ui.label("Space");
        ui.selectable_value(&mut state.transform_space, TransformSpace::Local, "Local")
            .on_hover_text("Move, rotate and scale along the object's own axes");
        ui.selectable_value(&mut state.transform_space, TransformSpace::Global, "Global")
            .on_hover_text("Move, rotate and scale along the scene's X/Y/Z axes");
        ui.separator();
        // Gizmo drags use the same AutoKey state as the inspector. Showing it
        // here makes it clear why dragging a handle does or does not write a
        // key at the current frame.
        ui.label(
            egui::RichText::new(if auto_key { "AutoKey ON" } else { "AutoKey OFF" })
                .color(if auto_key {
                    theme::ANIM_KEY
                } else {
                    theme::TEXT_FAINT
                })
                .small(),
        );
        ui.label(
            egui::RichText::new("Wheel zoom · right-drag orbit · middle-drag pan · left-click select")
                .weak()
                .small(),
        );
        ui.separator();
        ui.label("Look through");
        let current = state
            .look_through
            .and_then(|id| scene.plan.cameras.iter().find(|c| c.node == id))
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "Orbit".to_string());
        egui::ComboBox::from_id_salt(format!("viewport3d_camera_{pane}"))
            .selected_text(current)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut state.look_through, None, "Orbit");
                for cam in &scene.plan.cameras {
                    ui.selectable_value(&mut state.look_through, Some(cam.node), &cam.name);
                }
            });
        if let Some(cam) = state
            .look_through
            .and_then(|id| scene.plan.cameras.iter().find(|c| c.node == id))
        {
            ui.label(
                egui::RichText::new(format!(
                    "{:.0} mm  {:.0}°",
                    cam.camera.focal,
                    cam.camera.fov_x_deg()
                ))
                .weak()
                .small(),
            );
        }
    });
}

fn single_axis_point(axis: usize, value: f32) -> Vec3 {
    match axis {
        0 => Vec3::new(value, 0.0, 0.0),
        1 => Vec3::new(0.0, value, 0.0),
        _ => Vec3::new(0.0, 0.0, value),
    }
}

fn axis_point(a_axis: usize, a: f32, b_axis: usize, b: f32) -> Vec3 {
    let mut p = Vec3::ZERO;
    match a_axis {
        0 => p.x = a,
        1 => p.y = a,
        _ => p.z = a,
    }
    match b_axis {
        0 => p.x = b,
        1 => p.y = b,
        _ => p.z = b,
    }
    p
}

/// Draw a finite 20×20 grid on the plane spanned by two world axes. The floor
/// uses X/Z; Front uses X/Y and Side uses Z/Y, matching the Maya reference.
fn draw_grid_plane(
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    a_axis: usize,
    b_axis: usize,
) {
    let step = GRID_STEP;
    let half = GRID_HALF;
    let thin = Stroke::new(1.0_f32, Color32::from_gray(52));
    for i in 0..=GRID_CELLS {
        let t = -half + i as f32 * step;
        let is_axis = t.abs() < step * 0.01;
        let stroke_a = if is_axis {
            Stroke::new(1.0_f32, axis_colour(a_axis))
        } else {
            thin
        };
        let stroke_b = if is_axis {
            Stroke::new(1.0_f32, axis_colour(b_axis))
        } else {
            thin
        };
        if let (Some(p), Some(q)) = (
            view.screen(axis_point(a_axis, -half, b_axis, t), rect),
            view.screen(axis_point(a_axis, half, b_axis, t), rect),
        ) {
            painter.line_segment([p, q], stroke_a);
        }
        if let (Some(p), Some(q)) = (
            view.screen(axis_point(a_axis, t, b_axis, -half), rect),
            view.screen(axis_point(a_axis, t, b_axis, half), rect),
        ) {
            painter.line_segment([p, q], stroke_b);
        }
    }
    // The third primary is drawn through the origin so every view shows all
    // three axis colours even though its grid plane only spans two of them.
    let third = 3 - a_axis - b_axis;
    if let (Some(p), Some(q)) = (
        view.screen(single_axis_point(third, -half), rect),
        view.screen(single_axis_point(third, half), rect),
    ) {
        painter.line_segment([p, q], Stroke::new(1.0_f32, axis_colour(third)));
    }
}

fn draw_grid(painter: &egui::Painter, view: &View, rect: Rect, preset: ViewPreset) {
    match preset {
        ViewPreset::Persp | ViewPreset::Cam | ViewPreset::Top => {
            draw_grid_plane(painter, view, rect, 0, 2)
        }
        ViewPreset::Front => draw_grid_plane(painter, view, rect, 0, 1),
        ViewPreset::Side => draw_grid_plane(painter, view, rect, 2, 1),
    }
}

fn draw_frustum(
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    camera: &crate::engine::scene::Camera,
    aspect: f32,
) {
    let corners = camera.frustum_corners(aspect);
    let origin = camera.position();
    let stroke = Stroke::new(1.0_f32, Color32::from_rgb(110, 140, 180));

    if let Some(o) = view.screen(origin, rect) {
        // Four rays from the lens to the far corners.
        for i in 4..8 {
            if let Some(p) = view.screen(corners[i], rect) {
                painter.line_segment([o, p], Stroke::new(1.0_f32, Color32::from_rgb(70, 90, 115)));
            }
        }
        painter.circle_filled(o, 3.5, Color32::from_rgb(160, 190, 230));
    }
    // Near and far rectangles.
    for quad in [0usize, 4] {
        let mut pts = Vec::new();
        for i in 0..4 {
            if let Some(p) = view.screen(corners[quad + i], rect) {
                pts.push(p);
            }
        }
        if pts.len() == 4 {
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
    }
}

/// Draw one embedded icon with cheap view-independent flat shading.
///
/// The icons are layout aids, not shaded previews, so there is no depth buffer:
/// faces are sorted back-to-front by centroid depth and each gets its own
/// vertices with a flat colour. That keeps a cube readable from any orbit
/// angle without a second render pass.
fn draw_icon_mesh(
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    world: &Mat4,
    kind: IconKind,
    tint: Color32,
    intensity: f32,
    filled: bool,
) {
    draw_mesh_painter(
        painter,
        view,
        rect,
        icon_mesh(kind),
        world,
        tint,
        intensity,
        Some(ICON_WORLD_SIZE),
        None,
        filled,
        true,
        &[],
        false,
        None,
    );
}

/// Join two adjacent, coplanar triangles into one quad outline.
///
/// GLB exporters usually store each quadrilateral as two triangles sharing a
/// diagonal. The painter still fills triangles, but the wireframe draws the
/// four outside edges instead, which is what an artist means by a quad display.
/// Non-planar or non-convex pairs are left alone so arbitrary meshes are not
/// given misleading outlines.
fn quad_from_triangles(
    a: (usize, usize, usize),
    b: (usize, usize, usize),
    points: &[Vec3],
) -> Option<[usize; 4]> {
    let ta = [a.0, a.1, a.2];
    let tb = [b.0, b.1, b.2];
    let third_a = ta.iter().copied().find(|v| !tb.contains(v))?;
    let third_b = tb.iter().copied().find(|v| !ta.contains(v))?;
    let mut shared = None;
    for i in 0..3 {
        let u = ta[i];
        let v = ta[(i + 1) % 3];
        if u != v && tb.contains(&u) && tb.contains(&v) {
            shared = Some((u, v));
            break;
        }
    }
    let (s0, s1) = shared?;
    let na = (points[ta[1]] - points[ta[0]]).cross(points[ta[2]] - points[ta[0]]);
    let nb = (points[tb[1]] - points[tb[0]]).cross(points[tb[2]] - points[tb[0]]);
    if na.length() < 1.0e-8 || nb.length() < 1.0e-8 {
        return None;
    }
    if na.normalized().dot(nb.normalized()).abs() < 0.995 {
        return None;
    }
    for candidate in [[s1, third_a, s0, third_b], [s1, third_b, s0, third_a]] {
        if convex_quad(points, candidate) {
            return Some(candidate);
        }
    }
    None
}

fn convex_quad(points: &[Vec3], q: [usize; 4]) -> bool {
    let mut sign: Option<Vec3> = None;
    for i in 0..4 {
        let a = points[q[i]];
        let b = points[q[(i + 1) % 4]];
        let c = points[q[(i + 2) % 4]];
        let n = (b - a).cross(c - b);
        if n.length() < 1.0e-8 {
            return false;
        }
        let n = n.normalized();
        match sign {
            None => sign = Some(n),
            Some(s) if s.dot(n) < 0.0 => return false,
            Some(_) => {}
        }
    }
    true
}

/// Approximate the raster renderer's 3D Light response for the editing
/// viewport. Shadows are intentionally omitted: this is a placement preview,
/// not a second renderer, but colour, direction and falloff follow the same
/// rules so a lit card or model reads the same way in both views.
fn viewport_light_rgb(
    lights: &[CompiledLight],
    world: Vec3,
    normal: Vec3,
    enabled: bool,
) -> [f32; 3] {
    if !enabled || lights.is_empty() {
        return [1.0, 1.0, 1.0];
    }
    // A low neutral fill keeps back faces legible; it is not a 3D Light.
    let mut rgb = [0.18, 0.18, 0.18];
    for light in lights {
        let (direction, weight) = match light.kind {
            LightKind::Ambient | LightKind::Hdri => (normal, 0.35),
            LightKind::Direct => {
                let l = light.world.transform_vector(Vec3::Z);
                (if l.length() > 1.0e-5 { l.normalized() } else { normal }, 1.0)
            }
            LightKind::Point | LightKind::Spot => {
                let origin = light.world.transform_point(Vec3::ZERO);
                let delta = origin - world;
                let d = delta.length();
                if d < 1.0e-5 || d >= light.range {
                    continue;
                }
                let l = delta * (1.0 / d);
                let falloff = 1.0 - d / light.range;
                let mut w = falloff * falloff;
                if light.kind == LightKind::Spot {
                    let axis = light.world.transform_vector(-Vec3::Z);
                    let axis = if axis.length() > 1.0e-5 {
                        axis.normalized()
                    } else {
                        -l
                    };
                    let (outer, inner) = spot_cosines(light.spot_angle, light.spot_penumbra);
                    w *= spot_weight(axis.dot(-l), outer, inner);
                }
                (l, w)
            }
            LightKind::Planar => {
                let l = light.world.transform_vector(Vec3::Z);
                (if l.length() > 1.0e-5 { l.normalized() } else { normal }, 0.5)
            }
        };
        let ndotl = normal.dot(direction).abs().clamp(0.0, 1.0) * weight;
        let strength = light.intensity * ndotl;
        for k in 0..3 {
            rgb[k] += light.colour[k] * strength;
        }
    }
    rgb.map(|c| c.clamp(0.18, 1.6))
}

/// Project and shade a mesh through the egui painter. Shared by the embedded
/// icons and imported GLB parts so both follow the same orbit and scale rules.
fn draw_mesh_painter(
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    mesh: &crate::engine::scene::Mesh,
    world: &Mat4,
    tint: Color32,
    intensity: f32,
    target_size: Option<f32>,
    displacement: Option<&Displacement>,
    filled: bool,
    quad_wire: bool,
    lights: &[CompiledLight],
    lit: bool,
    plate: Option<&egui::TextureHandle>,
) {
    let Some((min, max)) = mesh.bounds() else { return };
    let extent = (max.x - min.x).max(max.y - min.y).max(max.z - min.z);
    if extent <= 1.0e-6 {
        return;
    }
    let normalise = target_size.map_or(1.0, |size| size / extent);

    let normal_m = match world.try_inverse() {
        Some(inv) => inv.transpose(),
        None => Mat4::IDENTITY,
    };
    let world_points: Vec<Vec3> = mesh
        .vertices
        .iter()
        .map(|v| {
            let point = world.transform_point(v.position * normalise);
            let Some(disp) = displacement else {
                return point;
            };
            let transformed = normal_m.transform_vector(v.normal);
            let normal = if transformed.length() > 1.0e-8 {
                transformed.normalized()
            } else {
                Vec3::Z
            };
            disp.displace_world(point, normal, v.uv, world)
        })
        .collect();
    let screen_points: Vec<Option<egui::Pos2>> = world_points
        .iter()
        .map(|p| view.screen(*p, rect))
        .collect();

    let mut raw_triangles: Vec<(f32, (usize, usize, usize))> = Vec::new();
    for corner in mesh.indices.chunks_exact(3) {
        let (a, b, c) = (corner[0] as usize, corner[1] as usize, corner[2] as usize);
        if let (Some(pa), Some(pb), Some(pc)) =
            (screen_points[a], screen_points[b], screen_points[c])
        {
            let area = (pb.x - pa.x) * (pc.y - pa.y) - (pb.y - pa.y) * (pc.x - pa.x);
            if area.abs() < 1.0e-6 {
                continue;
            }
            let centre = (world_points[a] + world_points[b] + world_points[c]) * (1.0 / 3.0);
            let depth = -view.view.transform_point(centre).z;
            raw_triangles.push((depth, (a, b, c)));
        }
    }
    // Fills stay triangulated because egui meshes are triangles. Wireframes
    // can still be quad outlines: join adjacent coplanar pairs before sorting.
    let mut wire_faces: Vec<(f32, Vec<usize>)> = Vec::new();
    if quad_wire {
        let mut used = vec![false; raw_triangles.len()];
        for i in 0..raw_triangles.len().saturating_sub(1) {
            if used[i] {
                continue;
            }
            let (_, a) = raw_triangles[i];
            let (_, b) = raw_triangles[i + 1];
            if let Some(q) = quad_from_triangles(a, b, &world_points) {
                used[i] = true;
                used[i + 1] = true;
                let centre = q
                    .iter()
                    .fold(Vec3::ZERO, |acc, &j| acc + world_points[j])
                    * (1.0 / q.len() as f32);
                let depth = -view.view.transform_point(centre).z;
                wire_faces.push((depth, q.to_vec()));
            }
        }
        for (i, (depth, t)) in raw_triangles.iter().enumerate() {
            if !used[i] {
                wire_faces.push((*depth, vec![t.0, t.1, t.2]));
            }
        }
    } else {
        wire_faces = raw_triangles
            .iter()
            .map(|(depth, t)| (*depth, vec![t.0, t.1, t.2]))
            .collect();
    }
    // Painter's algorithm: far faces first, near ones over them.
    wire_faces.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut triangles = raw_triangles.clone();
    triangles.sort_by(|a, b| b.0.total_cmp(&a.0));

    let key = Vec3::new(-0.4, 0.75, 0.5).normalized();
    let brightness = (0.55 + 0.45 * intensity.clamp(0.0, 2.0)) / 1.45;
    let mut out = egui::Mesh::default();
    if let Some(plate) = plate {
        out.texture_id = plate.id();
    }
    let wire = Stroke::new(
        0.8_f32,
        Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 210),
    );
    for (_, (a, b, c)) in triangles {
        let normal = (world_points[b] - world_points[a])
            .cross(world_points[c] - world_points[a]);
        let normal = if normal.length() > 1.0e-8 {
            normal.normalized()
        } else {
            Vec3::Y
        };
        let centre = (world_points[a] + world_points[b] + world_points[c]) * (1.0 / 3.0);
        let light = if lit && !lights.is_empty() {
            viewport_light_rgb(lights, centre, normal, true)
        } else {
            // Icons and unlit previews keep the original fixed key light.
            let diffuse = normal.dot(key).abs();
            let shade = (0.45 + 0.55 * diffuse) * brightness;
            [shade, shade, shade]
        };
        let colour = if plate.is_some() {
            Color32::from_rgb(
                (light[0].clamp(0.0, 1.0) * 255.0) as u8,
                (light[1].clamp(0.0, 1.0) * 255.0) as u8,
                (light[2].clamp(0.0, 1.0) * 255.0) as u8,
            )
        } else {
            Color32::from_rgb(
                ((tint.r() as f32) * light[0]).min(255.0) as u8,
                ((tint.g() as f32) * light[1]).min(255.0) as u8,
                ((tint.b() as f32) * light[2]).min(255.0) as u8,
            )
        };
        if filled {
            let base = out.vertices.len() as u32;
            for (p, v) in [
                (screen_points[a], mesh.vertices[a].uv),
                (screen_points[b], mesh.vertices[b].uv),
                (screen_points[c], mesh.vertices[c].uv),
            ] {
                out.vertices.push(egui::epaint::Vertex {
                    pos: p.unwrap(),
                    uv: egui::pos2(v[0], 1.0 - v[1]),
                    color: colour,
                });
            }
            out.add_triangle(base, base + 1, base + 2);
        }
    }
    // Wireframe is the primary viewport display for every 3D object. A quad
    // face contributes four edges, so the exported triangulation diagonal is
    // no longer drawn as if it were model geometry.
    for (_, corners) in wire_faces {
        for i in 0..corners.len() {
            let p = corners[i];
            let q = corners[(i + 1) % corners.len()];
            if let (Some(p), Some(q)) = (screen_points[p], screen_points[q]) {
                painter.line_segment([p, q], wire);
            }
        }
    }
    if !out.indices.is_empty() {
        painter.add(egui::Shape::mesh(out));
    }
}

/// Draw the camera and light icons carried by the compiled scene.
fn draw_icons(
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    plan: &ScenePlan,
    filled: bool,
) {
    for cam in &plan.cameras {
        draw_icon_mesh(
            painter,
            view,
            rect,
            &cam.camera.world(),
            IconKind::Camera,
            Color32::from_rgb(150, 185, 230),
            1.0,
            filled,
        );
    }
    for projector in &plan.projectors {
        draw_icon_mesh(
            painter,
            view,
            rect,
            &projector.camera.world(),
            IconKind::Projector,
            Color32::from_rgb(255, 190, 90),
            projector.opacity.max(0.25),
            filled,
        );
    }
    for emitter in &plan.emitters {
        draw_icon_mesh(
            painter,
            view,
            rect,
            &emitter.parent,
            IconKind::Emitter,
            Color32::from_rgb(200, 150, 240),
            1.0,
            filled,
        );
    }
    for volume in &plan.volumes {
        draw_icon_mesh(
            painter,
            view,
            rect,
            &volume_icon_matrix(volume),
            IconKind::Vdb,
            Color32::from_rgb(255, 170, 90),
            1.0,
            filled,
        );
    }
    for light in &plan.lights {
        let colour = Color32::from_rgb(
            (light.colour[0].clamp(0.0, 1.0) * 255.0) as u8,
            (light.colour[1].clamp(0.0, 1.0) * 255.0) as u8,
            (light.colour[2].clamp(0.0, 1.0) * 255.0) as u8,
        );
        draw_icon_mesh(
            painter,
            view,
            rect,
            &light.world,
            light.kind.icon(),
            colour,
            light.intensity,
            filled,
        );
    }
}

/// Resolve a model's Height plate into the displacement settings used by the
/// viewport. The renderer does the same in `ScanlineRender`, so the wireframe
/// and the Viewer show the same vertex positions.
fn model_displacement(
    model: &CompiledModel,
    textures: &HashMap<NodeId, Arc<Image>>,
) -> Option<Displacement> {
    let mut disp = model.material.as_ref()?.displacement.clone()?;
    if let Some(src) = model.sources.height {
        if let Some(img) = textures.get(&src) {
            disp.height_texture = Some(img.clone());
        }
    }
    Some(disp)
}

/// Draw imported GLB parts with their real colour plate and the scene lights.
/// The wireframe remains the editing layer; fill/textured previews sit under it.
fn draw_models(
    state: &mut Viewport3D,
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    scene: &SceneFrame<'_>,
    ctx: &egui::Context,
) {
    let plan = scene.plan;
    let textures = scene.textures;
    for model in &plan.models {
        let displacement = model_displacement(model, textures);
        let time = model.model.time_for_frame(scene.frame, scene.fps);
        let color_plate = model
            .sources
            .color
            .filter(|src| textures.contains_key(src))
            .map(|src| texture_for(state, ctx, scene, src, scene.frame));
        for (index, part) in model.model.parts.iter().enumerate() {
            let material = model.material.as_ref().unwrap_or(&part.material);
            let c = material.base_color;
            let tint = Color32::from_rgba_unmultiplied(
                (c[0].clamp(0.0, 1.0) * 255.0) as u8,
                (c[1].clamp(0.0, 1.0) * 255.0) as u8,
                (c[2].clamp(0.0, 1.0) * 255.0) as u8,
                (c[3].clamp(0.0, 1.0) * 255.0) as u8,
            );
            draw_mesh_painter(
                painter,
                view,
                rect,
                &part.mesh,
                &(model.world * model.model.part_world(index, time)),
                tint,
                1.0,
                None,
                displacement.as_ref(),
                state.show_filled || color_plate.is_some(),
                true,
                &plan.lights,
                state.show_lighting,
                color_plate.as_ref(),
            );
        }
    }
}

/// Draw 3D Text built on the mesh path. It is a real triangle mesh with a flat
/// colour or a wired 3D Material, so it goes through the same painter as
/// imported models: the automatic UVs give the material's plates a frame.
fn draw_texts(
    state: &mut Viewport3D,
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    scene: &SceneFrame<'_>,
    ctx: &egui::Context,
) {
    let textures = scene.textures;
    for text in &scene.plan.texts {
        let displacement = text_displacement(text, textures);
        let color_plate = text
            .sources
            .color
            .filter(|src| textures.contains_key(src))
            .map(|src| texture_for(state, ctx, scene, src, scene.frame));
        let c = text.material.base_color;
        let tint = Color32::from_rgba_unmultiplied(
            (c[0].clamp(0.0, 1.0) * 255.0) as u8,
            (c[1].clamp(0.0, 1.0) * 255.0) as u8,
            (c[2].clamp(0.0, 1.0) * 255.0) as u8,
            (c[3].clamp(0.0, 1.0) * 255.0) as u8,
        );
        draw_mesh_painter(
            painter,
            view,
            rect,
            &text.mesh,
            &text.world,
            tint,
            1.0,
            None,
            displacement.as_ref(),
            state.show_filled || color_plate.is_some(),
            true,
            &scene.plan.lights,
            text.lit && state.show_lighting,
            color_plate.as_ref(),
        );
    }
}

/// Resolve a text's Height plate into viewport displacement, the same way the
/// renderer does it for models.
fn text_displacement(
    text: &CompiledText,
    textures: &HashMap<NodeId, Arc<Image>>,
) -> Option<Displacement> {
    let mut disp = text.material.displacement.clone()?;
    if let Some(src) = text.sources.height {
        if let Some(img) = textures.get(&src) {
            disp.height_texture = Some(img.clone());
        }
    }
    Some(disp)
}

/// Hit a 3D Text mesh. It has no displacement and no per-part animation, so
/// this is the model walk without those two branches.
fn pick_text(
    plan: &ScenePlan,
    view: &View,
    rect: Rect,
    pointer: Pos2,
) -> Option<NodeId> {
    let mut best: Option<(f32, NodeId)> = None;
    for text in &plan.texts {
        let world_points: Vec<Vec3> = text
            .mesh
            .vertices
            .iter()
            .map(|v| text.world.transform_point(v.position))
            .collect();
        let screen: Vec<Option<Pos2>> = world_points
            .iter()
            .map(|p| view.screen(*p, rect))
            .collect();
        for tri in text.mesh.indices.chunks_exact(3) {
            let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if let (Some(pa), Some(pb), Some(pc)) = (screen[a], screen[b], screen[c]) {
                if point_in_triangle(pointer, pa, pb, pc) {
                    let centre =
                        (world_points[a] + world_points[b] + world_points[c]) * (1.0 / 3.0);
                    let depth = -view.view.transform_point(centre).z;
                    if best.map_or(true, |(prev, _)| depth < prev) {
                        best = Some((depth, text.node));
                    }
                }
            }
        }
    }
    best.map(|(_, node)| node)
}

/// Hit an icon by its projected origin. Icons are small layout markers, so a
/// centre test is more forgiving than asking the pointer to land inside one of
/// the OBJ's thin triangles.
fn pick_icon(plan: &ScenePlan, view: &View, rect: Rect, pointer: egui::Pos2) -> Option<NodeId> {
    let mut best: Option<(f32, NodeId)> = None;
    let consider = |origin: Vec3, node: NodeId, best: &mut Option<(f32, NodeId)>| {
        if let Some(p) = view.screen(origin, rect) {
            let d = p.distance(pointer);
            if d <= 14.0 && best.map_or(true, |(prev, _)| d < prev) {
                *best = Some((d, node));
            }
        }
    };
    for cam in &plan.cameras {
        consider(cam.camera.world().transform_point(Vec3::ZERO), cam.node, &mut best);
    }
    for projector in &plan.projectors {
        consider(
            projector.camera.world().transform_point(Vec3::ZERO),
            projector.node,
            &mut best,
        );
    }
    for light in &plan.lights {
        consider(light.world.transform_point(Vec3::ZERO), light.node, &mut best);
    }
    for volume in &plan.volumes {
        // The VDB icon is drawn at the volume centre, so clicking it selects
        // the volume and reveals its gizmo.
        consider(
            volume_icon_matrix(volume).transform_point(Vec3::ZERO),
            volume.node,
            &mut best,
        );
    }
    best.map(|(_, node)| node)
}

/// Placement matrix of the VDB viewport icon. A fitted volume pivots about
/// its reference centre, so the icon sits on that centre instead of the node
/// origin; the gizmo uses the same point as its pivot.
fn volume_icon_matrix(volume: &CompiledVolume) -> Mat4 {
    if volume.placement == 2 {
        crate::engine::scene::volume::parent_about_center(
            &volume.parent,
            volume.scale,
            volume.reference_pivot,
        ) * Mat4::translation(volume.reference_pivot)
    } else {
        volume.parent
    }
}

fn point_in_triangle(p: Pos2, a: Pos2, b: Pos2, c: Pos2) -> bool {
    let d1 = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
    let d2 = (c.x - b.x) * (p.y - b.y) - (c.y - b.y) * (p.x - b.x);
    let d3 = (a.x - c.x) * (p.y - c.y) - (a.y - c.y) * (p.x - c.x);
    let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(neg && pos)
}

/// Pick an imported mesh by projecting its triangles. Models are real geometry,
/// so clicking the silhouette should select the 3D Model node, not just its
/// origin.
fn pick_model(
    plan: &ScenePlan,
    view: &View,
    rect: Rect,
    pointer: Pos2,
    textures: &HashMap<NodeId, Arc<Image>>,
    frame: i32,
    fps: f32,
) -> Option<NodeId> {
    fn walk_model(
        model: &CompiledModel,
        view: &View,
        rect: Rect,
        pointer: Pos2,
        displacement: Option<&Displacement>,
        time: f32,
    ) -> Option<f32> {
        let mut best = None;
        for (index, part) in model.model.parts.iter().enumerate() {
            let world = model.world * model.model.part_world(index, time);
            let normal_m = match world.try_inverse() {
                Some(inv) => inv.transpose(),
                None => Mat4::IDENTITY,
            };
            let world_points: Vec<Vec3> = part
                .mesh
                .vertices
                .iter()
                .map(|v| {
                    let point = world.transform_point(v.position);
                    let Some(disp) = displacement else {
                        return point;
                    };
                    let transformed = normal_m.transform_vector(v.normal);
                    let normal = if transformed.length() > 1.0e-8 {
                        transformed.normalized()
                    } else {
                        Vec3::Z
                    };
                    disp.displace_world(point, normal, v.uv, &world)
                })
                .collect();
            let screen: Vec<Option<Pos2>> = world_points
                .iter()
                .map(|p| view.screen(*p, rect))
                .collect();
            for tri in part.mesh.indices.chunks_exact(3) {
                let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                if let (Some(pa), Some(pb), Some(pc)) = (screen[a], screen[b], screen[c]) {
                    if point_in_triangle(pointer, pa, pb, pc) {
                        let centre = (world_points[a] + world_points[b] + world_points[c])
                            * (1.0 / 3.0);
                        let depth = -view.view.transform_point(centre).z;
                        if best.map_or(true, |prev: f32| depth < prev) {
                            best = Some(depth);
                        }
                    }
                }
            }
        }
        best
    }

    let mut best: Option<(f32, NodeId)> = None;
    for model in &plan.models {
        let displacement = model_displacement(model, textures);
        let time = model.model.time_for_frame(frame, fps);
        if let Some(depth) = walk_model(model, view, rect, pointer, displacement.as_ref(), time) {
            if best.map_or(true, |(prev, _)| depth < prev) {
                best = Some((depth, model.node));
            }
        }
    }
    best.map(|(_, node)| node)
}

/// A Transform 3D has no surface of its own. Its origin gets a small marker in
/// the viewport and the same forgiving centre test used by camera/light icons.
fn pick_transform(plan: &ScenePlan, view: &View, rect: Rect, pointer: Pos2) -> Option<NodeId> {
    let mut best: Option<(f32, NodeId)> = None;
    for t in &plan.transforms {
        if let Some(p) = view.screen(t.world.transform_point(Vec3::ZERO), rect) {
            let d = p.distance(pointer);
            if d <= 12.0 && best.map_or(true, |(prev, _)| d < prev) {
                best = Some((d, t.node));
            }
        }
    }
    best.map(|(_, node)| node)
}

fn draw_transform_markers(
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    plan: &ScenePlan,
    selected: Option<NodeId>,
) {
    let stroke = Stroke::new(1.2_f32, Color32::from_rgb(240, 180, 80));
    for t in &plan.transforms {
        if selected == Some(t.node) {
            continue;
        }
        if let Some(p) = view.screen(t.world.transform_point(Vec3::ZERO), rect) {
            let r = 4.0_f32;
            painter.line_segment([Pos2::new(p.x - r, p.y), Pos2::new(p.x + r, p.y)], stroke);
            painter.line_segment([Pos2::new(p.x, p.y - r), Pos2::new(p.x, p.y + r)], stroke);
        }
    }
}

/// Camera-facing axes for particle billboards in an editing view.
fn view_axes(view: &View) -> (Vec3, Vec3) {
    let inv = view.view.inverse();
    (
        inv.transform_vector(Vec3::X).normalized(),
        inv.transform_vector(Vec3::Y).normalized(),
    )
}

/// Replay one emitter with the viewport's snapshot cache. Swapping emitter or
/// settings clears the cache so a slider edit is reflected immediately.
fn simulate_emitter(
    state: &mut Viewport3D,
    emitter: &CompiledEmitter,
    frame: i32,
    fps: f32,
) -> Vec<SimParticle> {
    if state.particle_config != Some(emitter.config) {
        state.particle_cpu.clear();
        state.particle_config = Some(emitter.config);
    }
    let mut pool = vec![
        SimParticle::zeroed();
        emitter.config.max().min(crate::engine::scene::particle_system::MAX_PARTICLES)
    ];
    state.particle_cpu.simulate_into(
        &emitter.config,
        frame.saturating_add(emitter.simulation_start),
        fps,
        &mut pool,
    );
    pool.into_iter().filter(|p| p.alive()).collect()
}

fn draw_particles(
    state: &mut Viewport3D,
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    scene: &SceneFrame<'_>,
    ctx: &egui::Context,
) {
    if scene.plan.emitters.is_empty() {
        return;
    }
    let (right, up) = view_axes(view);
    let forward = right.cross(up) * -1.0;
    // Collect first so the mutable snapshot cache is not borrowed while the
    // painter consumes the texture handle.
    let frames: Vec<(NodeId, Vec<SimParticle>)> = scene
        .plan
        .emitters
        .iter()
        .filter(|e| scene.textures.contains_key(&e.node))
        .map(|e| (e.node, simulate_emitter(state, e, scene.frame, scene.fps)))
        .collect();
    for (node_id, particles) in frames {
        let Some(emitter) = scene.plan.emitters.iter().find(|e| e.node == node_id) else {
            continue;
        };
        let tex = texture_for(state, ctx, scene, emitter.node, scene.frame);
        let corners = unit_quad_corners();
        for p in particles {
            let position = emitter.parent.transform_point(scene_vec3(p.position()));
            let size = p.size() * emitter.scale;
            let colour = p.tint();
            let velocity = Vec3::new(
                p.velocity_life[0],
                p.velocity_life[1],
                p.velocity_life[2],
            );
            let world_velocity = emitter.parent.transform_vector(velocity);
            let world = if emitter.motion_blur > 0.0 {
                if emitter.face_camera {
                    motion_blur_world(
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
                    let plane_right = emitter.parent.transform_vector(Vec3::X).normalized();
                    let plane_up = emitter.parent.transform_vector(Vec3::Y).normalized();
                    motion_blur_world(
                        plane_right,
                        plane_up,
                        plane_right.cross(plane_up) * -1.0,
                        position,
                        size,
                        p.shape[2],
                        world_velocity,
                        emitter.motion_blur,
                    )
                }
            } else if emitter.face_camera {
                billboard_world_rotated(right, up, position, size, p.shape[2])
            } else {
                sprite_world_emitter(emitter.parent, position, size, p.shape[2])
            };
            let screen: Vec<Option<Pos2>> = corners
                .iter()
                .map(|c| view.screen(world.transform_point(*c), rect))
                .collect();
            if !screen.iter().all(|s| s.is_some()) {
                continue;
            }
            let pts: Vec<Pos2> = screen.iter().filter_map(|s| *s).collect();
            if state.show_filled || state.show_card_textures {
                let tint = if emitter.blend_additive {
                    // egui blends premultiplied vertex colours with
                    // `src + dst * (1 - src.a)`. A zero-alpha vertex colour
                    // carrying the particle's premultiplied light therefore
                    // adds it to the viewport instead of dimming brighter
                    // sprites underneath.
                    let a = colour[3].clamp(0.0, 1.0);
                    Color32::from_rgba_premultiplied(
                        (colour[0].clamp(0.0, 1.0) * a * 255.0) as u8,
                        (colour[1].clamp(0.0, 1.0) * a * 255.0) as u8,
                        (colour[2].clamp(0.0, 1.0) * a * 255.0) as u8,
                        0,
                    )
                } else {
                    Color32::from_rgba_unmultiplied(
                        (colour[0].clamp(0.0, 1.0) * 255.0) as u8,
                        (colour[1].clamp(0.0, 1.0) * 255.0) as u8,
                        (colour[2].clamp(0.0, 1.0) * 255.0) as u8,
                        (colour[3].clamp(0.0, 1.0) * 255.0) as u8,
                    )
                };
                let mut mesh = egui::Mesh::default();
                mesh.texture_id = tex.id();
                for (k, p2) in pts.iter().enumerate() {
                    mesh.vertices.push(egui::epaint::Vertex {
                        pos: *p2,
                        uv: egui::pos2(QUAD_UVS[k][0], QUAD_UVS[k][1]),
                        color: tint,
                    });
                }
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                painter.add(egui::Shape::mesh(mesh));
            }
            // Wireframe-first: a small square marks every particle even when
            // Fill is off, so an emitter stays readable while it is placed.
            let centre = view.screen(position, rect).unwrap_or(pts[0]);
            let side = (centre.x - pts[0].x).abs().max(2.0);
            let stroke = Stroke::new(
                0.9_f32,
                if state.selected == Some(emitter.node) {
                    Color32::from_rgb(240, 180, 80)
                } else {
                    Color32::from_rgba_unmultiplied(210, 220, 235, 170)
                },
            );
            painter.rect_stroke(
                Rect::from_center_size(centre, egui::Vec2::splat(side)),
                0.0,
                stroke,
            );
        }
    }
}

fn pick_particles(
    state: &mut Viewport3D,
    plan: &ScenePlan,
    view: &View,
    rect: Rect,
    pointer: Pos2,
    frame: i32,
    fps: f32,
) -> Option<NodeId> {
    if plan.emitters.is_empty() {
        return None;
    }
    for emitter in &plan.emitters {
        for p in simulate_emitter(state, emitter, frame, fps) {
            let position = emitter.parent.transform_point(scene_vec3(p.position()));
            let Some(screen) = view.screen(position, rect) else { continue };
            let depth = (-view.view.transform_point(position).z).max(view.near);
            let size = p.size() * emitter.scale;
            let radius = (view.pixel_at(depth, rect) * size * 0.5).max(3.0);
            if (pointer - screen).length() <= radius {
                return Some(emitter.node);
            }
        }
    }
    None
}

/// Card plates are visible by default; `Fill` still forces the same pass for
/// every object. Kept as a helper so the viewport default can be regression
/// tested without constructing a painter.
fn card_fill_visible(state: &Viewport3D) -> bool {
    state.show_card_textures || state.show_filled
}

fn draw_cards(
    state: &mut Viewport3D,
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    scene: &SceneFrame<'_>,
    ctx: &egui::Context,
) {
    // One plate, sampled once per card. The renderer also uses the first
    // enabled projector, so this preview agrees with the final ScanlineRender.
    let projector = if state.show_projection {
        scene.plan.active_projector().and_then(|p| {
            if p.opacity <= 0.0 {
                return None;
            }
            p.texture_source
                .filter(|src| scene.textures.contains_key(src))
                .map(|src| (src, p.camera, p.opacity))
        })
    } else {
        None
    };

    // Painter's order: egui draws in submission order, so sort back to front by
    // distance from the eye.
    let mut order: Vec<usize> = (0..scene.plan.cards.len()).collect();
    let depth = |i: usize| -> f32 {
        let c = &scene.plan.cards[i];
        let centre = c.world.transform_point(Vec3::ZERO);
        (centre - view.eye).length()
    };
    order.sort_by(|&a, &b| depth(b).partial_cmp(&depth(a)).unwrap_or(std::cmp::Ordering::Equal));

    for card_index in order {
        let card = &scene.plan.cards[card_index];
        let (world, nx, ny) = card_grid_world(card);
        let stride = nx + 1;
        let screen: Vec<Option<Pos2>> = world.iter().map(|p| view.screen(*p, rect)).collect();
        let at = |index: usize| screen.get(index).copied().flatten();
        let all_visible = screen.iter().all(|s| s.is_some());

        // Cards can carry their source plate independently of the general
        // Fill toggle. The subdivision wire below is always drawn afterwards,
        // so a textured card still reads as an editable 3D object. Other
        // objects keep the global Fill behaviour.
        if all_visible && card_fill_visible(state) {
            let centre = card.world.transform_point(Vec3::ZERO);
            let normal = if world.len() > stride + 1 {
                let edge_u = world[1] - world[0];
                let edge_v = world[stride] - world[0];
                let n = edge_u.cross(edge_v);
                if n.length() > 1.0e-8 { n.normalized() } else { Vec3::Z }
            } else {
                Vec3::Z
            };
            let light = viewport_light_rgb(&scene.plan.lights, centre, normal, state.show_lighting);
            let texture_node = card
                .texture_source
                .or_else(|| card.text.as_ref().map(|_| card.node));
            match texture_node {
                Some(src) if scene.textures.contains_key(&src) => {
                    let tex = texture_for(state, ctx, scene, src, scene.frame);
                    let mut mesh = egui::Mesh::default();
                    mesh.texture_id = tex.id();
                    let tint = Color32::from_rgba_unmultiplied(
                        ((card.tint[0].clamp(0.0, 1.0) * light[0]).min(1.0) * 255.0) as u8,
                        ((card.tint[1].clamp(0.0, 1.0) * light[1]).min(1.0) * 255.0) as u8,
                        ((card.tint[2].clamp(0.0, 1.0) * light[2]).min(1.0) * 255.0) as u8,
                        (card.opacity.clamp(0.0, 1.0) * 255.0) as u8,
                    );
                    for row in 0..=ny {
                        for col in 0..=nx {
                            let u = col as f32 / nx as f32;
                            let v = row as f32 / ny as f32;
                            mesh.vertices.push(egui::epaint::Vertex {
                                pos: at(row * stride + col).unwrap(),
                                uv: egui::pos2(u, 1.0 - v),
                                color: tint,
                            });
                        }
                    }
                    for row in 0..ny {
                        for col in 0..nx {
                            let a = row * stride + col;
                            let b = a + 1;
                            let c = b + stride;
                            let d = a + stride;
                            mesh.add_triangle(a as u32, b as u32, c as u32);
                            mesh.add_triangle(a as u32, c as u32, d as u32);
                        }
                    }
                    painter.add(egui::Shape::mesh(mesh));
                }
                _ => {
                    let base = if card.double_sided { [90, 110, 140] } else { [80, 95, 120] };
                    let fill = Color32::from_rgba_unmultiplied(
                        ((base[0] as f32) * light[0]).min(255.0) as u8,
                        ((base[1] as f32) * light[1]).min(255.0) as u8,
                        ((base[2] as f32) * light[2]).min(255.0) as u8,
                        110,
                    );
                    for row in 0..ny {
                        for col in 0..nx {
                            let a = row * stride + col;
                            let pts = [at(a), at(a + 1), at(a + stride + 1), at(a + stride)]
                                .into_iter()
                                .flatten()
                                .collect();
                            painter.add(egui::Shape::convex_polygon(pts, fill, Stroke::NONE));
                        }
                    }
                }
            }
        }

        // Projected plates are composited over the card's own surface, exactly
        // as `apply_projectors` does in ScanlineRender. Sampling the plate in
        // card UV space makes the viewport show what the card receives before
        // the full render, including falloff outside the projector frustum.
        if let Some((src, camera, opacity)) = projector {
            let (plate_world, pnx, pny) = card_grid_world_with(
                card,
                card.subdiv_x.max(PROJECTION_PREVIEW_SUBDIV),
                card.subdiv_y.max(PROJECTION_PREVIEW_SUBDIV),
            );
            let plate_stride = pnx + 1;
            let plate_screen: Vec<Option<Pos2>> = plate_world
                .iter()
                .map(|p| view.screen(*p, rect))
                .collect();
            if plate_screen.iter().all(|s| s.is_some()) {
                let tex = texture_for(state, ctx, scene, src, scene.frame);
                let mut mesh = egui::Mesh::default();
                mesh.texture_id = tex.id();
                let perspective = camera.projection == Projection::Perspective;
                let view_proj = camera.view_projection(scene.aspect);
                let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                for row in 0..=pny {
                    for col in 0..=pnx {
                        let world = plate_world[row * plate_stride + col];
                        let uv = projector_plate_uv(&view_proj, world, perspective);
                        let colour = if uv.is_some() {
                            Color32::from_rgba_unmultiplied(255, 255, 255, alpha)
                        } else {
                            Color32::TRANSPARENT
                        };
                        mesh.vertices.push(egui::epaint::Vertex {
                            pos: plate_screen[row * plate_stride + col].unwrap(),
                            uv: uv.unwrap_or(Pos2::ZERO),
                            color: colour,
                        });
                    }
                }
                for row in 0..pny {
                    for col in 0..pnx {
                        let a = row * plate_stride + col;
                        let b = a + 1;
                        let c = b + plate_stride;
                        let d = a + plate_stride;
                        mesh.add_triangle(a as u32, b as u32, c as u32);
                        mesh.add_triangle(a as u32, c as u32, d as u32);
                    }
                }
                painter.add(egui::Shape::mesh(mesh));
            }
        }

        let selected = state.selected == Some(card.node);
        let border = if selected {
            Stroke::new(1.6_f32, Color32::from_rgb(240, 180, 80))
        } else {
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(190, 200, 215, 170))
        };
        let mut perimeter = Vec::with_capacity(2 * (nx + ny));
        for col in 0..=nx {
            perimeter.push(col);
        }
        for row in 1..=ny {
            perimeter.push(row * stride + nx);
        }
        for col in (0..nx).rev() {
            perimeter.push(ny * stride + col);
        }
        for row in (1..ny).rev() {
            perimeter.push(row * stride);
        }
        if all_visible {
            let pts: Vec<Pos2> = perimeter.iter().filter_map(|index| at(*index)).collect();
            painter.add(egui::Shape::closed_line(pts, border));
        } else {
            for k in 0..perimeter.len() {
                let a = perimeter[k];
                let b = perimeter[(k + 1) % perimeter.len()];
                if let (Some(p), Some(q)) = (at(a), at(b)) {
                    painter.line_segment([p, q], border);
                }
            }
        }

        // The 10×10 control mesh by default. These are real subdivisions:
        // Bend moves these exact vertices in both the editor and the render.
        let mesh_stroke = if selected {
            Stroke::new(0.8_f32, Color32::from_rgb(240, 180, 80))
        } else {
            Stroke::new(0.8_f32, Color32::from_rgba_unmultiplied(150, 170, 190, 120))
        };
        for col in 0..=nx {
            for row in 0..ny {
                let a = row * stride + col;
                if let (Some(p), Some(q)) = (at(a), at(a + stride)) {
                    painter.line_segment([p, q], mesh_stroke);
                }
            }
        }
        for row in 0..=ny {
            for col in 0..nx {
                let a = row * stride + col;
                if let (Some(p), Some(q)) = (at(a), at(a + 1)) {
                    painter.line_segment([p, q], mesh_stroke);
                }
            }
        }
    }
}

/// Backdrop frame corners, in camera-local space at `-distance` on Z.
///
/// The plate is sized from the camera's own lens, so it fills exactly the
/// frame when this pane looks through that camera, whatever the focal length
/// or film back. Orthographic cameras use their explicit frame height.
pub fn backdrop_corners(cam: &Camera, aspect: f32, distance: f32) -> [Vec3; 4] {
    let aspect = if aspect.is_finite() && aspect > 1e-3 { aspect } else { 1.0 };
    let d = distance.max(1e-3);
    let (half_w, half_h) = match cam.projection {
        Projection::Orthographic => {
            let h = cam.ortho_height.max(1e-4) * 0.5;
            (h * aspect, h)
        }
        _ => {
            let tx = (cam.fov_x_deg() * 0.5).to_radians().tan().max(1e-6);
            let ty = (cam.fov_y_deg(aspect) * 0.5).to_radians().tan().max(1e-6);
            (d * tx, d * ty)
        }
    };
    [
        Vec3::new(-half_w, -half_h, -d),
        Vec3::new(half_w, -half_h, -d),
        Vec3::new(half_w, half_h, -d),
        Vec3::new(-half_w, half_h, -d),
    ]
}

fn backdrop_texture(
    state: &mut Viewport3D,
    ctx: &egui::Context,
    node: NodeId,
    path: &str,
    scene: &SceneFrame<'_>,
) -> Option<egui::TextureHandle> {
    let key = (node, path.to_string());
    match state.bg_textures.get(&key) {
        Some(Some(tex)) => return Some(tex.clone()),
        Some(None) => return None,
        None => {}
    }
    let loaded = crate::engine::load_still(path).ok().map(|img| {
        let small = downscale(&img, MAX_TEXTURE_SIZE);
        let data = small.to_rgba8_display(0.0, 0, scene.encode);
        ctx.load_texture(
            format!("viewport3d_bg_{node}"),
            egui::ColorImage::from_rgba_unmultiplied([small.w, small.h], &data),
            egui::TextureOptions::LINEAR,
        )
    });
    state.bg_textures.insert(key, loaded.clone());
    loaded
}

/// The camera's optional IMG plate. When present it wins over the still file
/// chosen in Parameters, so an animated comp branch can drive the backdrop.
fn camera_plate_source(node: &crate::model::Node) -> Option<crate::model::NodeId> {
    node.inputs.first().copied().flatten()
}

/// Draw each enabled 3D Camera backdrop as a flat plate in front of its lens.
fn draw_camera_backdrops(
    state: &mut Viewport3D,
    painter: &egui::Painter,
    scene: &SceneFrame<'_>,
    ctx: &egui::Context,
    rect: Rect,
    preset: ViewPreset,
) {
    if scene.plan.cameras.is_empty() {
        return;
    }
    let aspect = rect.width() / rect.height().max(1.0);
    let view = state.preset_view(scene.plan, preset, aspect);
    for cam in &scene.plan.cameras {
        let Some(node) = scene.eval_graph.node(cam.node) else {
            continue;
        };
        let plate = camera_plate_source(node);
        // A wired IMG plate replaces the Parameters file picker entirely and
        // is shown as soon as it is connected. Use Opacity to hide it.
        if plate.is_none() && !node.b("bg_enabled") {
            continue;
        }
        let path = node.t("bg_path");
        if plate.is_none() && path.trim().is_empty() {
            continue;
        }
        let opacity = node.f("bg_opacity").clamp(0.0, 1.0);
        if opacity <= 0.0 {
            continue;
        }
        let tex = match plate {
            Some(src) if scene.textures.contains_key(&src) => {
                texture_for(state, ctx, scene, src, scene.frame)
            }
            Some(_) => continue,
            None => {
                let Some(tex) = backdrop_texture(state, ctx, cam.node, &path, scene) else {
                    continue;
                };
                tex
            }
        };
        let world = cam.camera.world();
        let corners = backdrop_corners(&cam.camera, scene.aspect, node.f("bg_distance"));
        let screen: Vec<Option<Pos2>> = corners
            .iter()
            .map(|p| view.screen(world.transform_point(*p), rect))
            .collect();
        if !screen.iter().all(|s| s.is_some()) {
            continue;
        }
        let mut mesh = egui::Mesh::default();
        mesh.texture_id = tex.id();
        let tint = Color32::from_rgba_unmultiplied(255, 255, 255, (opacity * 255.0) as u8);
        let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        for (i, p) in screen.iter().enumerate() {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: p.unwrap(),
                uv: egui::pos2(uvs[i][0], uvs[i][1]),
                color: tint,
            });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// Upload (or reuse) the texture for one card source.
fn texture_for(
    state: &mut Viewport3D,
    ctx: &egui::Context,
    scene: &SceneFrame<'_>,
    src: NodeId,
    frame: i32,
) -> egui::TextureHandle {
    let key = (src, frame);
    if let Some(tex) = state.textures.get(&key) {
        return tex.clone();
    }
    let Some(img) = scene.textures.get(&src) else {
        return ctx.load_texture(
            "viewport3d_missing",
            egui::ColorImage::from_rgba_unmultiplied([1, 1], &[0, 0, 0, 0]),
            egui::TextureOptions::LINEAR,
        );
    };
    let small = downscale(img, MAX_TEXTURE_SIZE);
    let data = small.to_rgba8_display(0.0, 0, scene.encode);
    let ci = egui::ColorImage::from_rgba_unmultiplied([small.w, small.h], &data);
    let tex = ctx.load_texture(format!("viewport3d_{src}"), ci, egui::TextureOptions::LINEAR);
    // Only keep the current frame's textures; a scrub would otherwise grow the
    // cache without bound.
    state.textures.retain(|(_, f), _| *f == frame);
    state.textures.insert(key, tex.clone());
    tex
}

/// Downsample to fit `max` on the longest side. Returns a clone when the image
/// already fits, so a small texture is not resampled for nothing.
fn downscale(img: &Image, max: usize) -> Image {
    let longest = img.w.max(img.h);
    if longest <= max {
        return img.clone();
    }
    let scale = max as f32 / longest as f32;
    let w = ((img.w as f32 * scale).round() as usize).max(1);
    let h = ((img.h as f32 * scale).round() as usize).max(1);
    img.resized(w, h)
}

/// Length of the gizmo arms, in screen pixels.
const HANDLE_PX: f32 = 70.0;
/// How close the pointer must be to grab a handle. The old 9 px radius made
/// the rings and arrows feel unusable; DCC gizmos forgive a wider miss.
const HANDLE_GRAB_PX: f32 = 14.0;
/// Ignore rotation pointer samples this close to the pivot, where `atan2`
/// flips by 180 degrees for a one-pixel move.
const ROTATION_MIN_RADIUS_PX: f32 = 24.0;
/// A transform slider/gizmo drag with Shift held moves at this fraction of
/// the normal speed, for final alignment.
const FINE_DRAG_FACTOR: f32 = 0.12;

fn axis_unit(i: usize) -> Vec3 {
    match i {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    }
}

/// Gizmo and grid axes use the exact primaries requested: X pure red, Y pure
/// green, Z pure blue. No tinting, so a handle is never ambiguous.
fn handle_colour(i: usize) -> Color32 {
    axis_colour(i)
}

/// The pivot a gizmo acts on: the centre of the card in world space.
fn card_pivot(card: &crate::engine::scene::CompiledCard) -> Vec3 {
    card.world.transform_point(Vec3::ZERO)
}

/// A card's translate/rotate knobs act in its parent's space, so the gizmo axes
/// must be the parent's axes, not the world's. Kept for the gizmo unit tests;
/// production code goes through `GizmoFrame`.
#[cfg(test)]
fn card_axis(card: &crate::engine::scene::CompiledCard, i: usize) -> Vec3 {
    card.parent.transform_vector(axis_unit(i)).normalized()
}

impl GizmoFrame {
    fn from_card(card: &CompiledCard, graph: &Graph) -> Self {
        // A 3D Text compiles to one or more card layers, but its knobs are the
        // same translate/rotate/scale knobs as a 3D Model, not Width/Height.
        let is_text = graph
            .node(card.node)
            .map(|n| n.kind == NodeKind::Text3D)
            .unwrap_or(false);
        Self {
            node: card.node,
            pivot: card_pivot(card),
            parent: card.parent,
            world: card.world,
            target: if is_text {
                GizmoTarget::AxesObject
            } else {
                GizmoTarget::Card
            },
            scale_locked: graph.node(card.node).map(|n| n.b("lock_scale")).unwrap_or(false),
        }
    }

    fn from_transform(transform: &CompiledTransform) -> Self {
        Self {
            node: transform.node,
            pivot: transform.world.transform_point(Vec3::ZERO),
            parent: transform.parent,
            world: transform.world,
            target: GizmoTarget::Transform,
            scale_locked: false,
        }
    }

    /// A camera's effective world matrix already includes its rig, and the
    /// camera model keeps that parent matrix, so the gizmo axes match the space
    /// its Translate/Rotate knobs act in.
    fn from_camera(camera: &CompiledCamera) -> Self {
        Self {
            node: camera.node,
            pivot: camera.camera.world().transform_point(Vec3::ZERO),
            parent: camera.camera.parent,
            world: camera.camera.world(),
            target: GizmoTarget::UniformObject,
            scale_locked: false,
        }
    }

    fn from_projector(projector: &crate::engine::scene::CompiledProjector) -> Self {
        Self {
            node: projector.node,
            pivot: projector.camera.world().transform_point(Vec3::ZERO),
            parent: projector.camera.parent,
            world: projector.camera.world(),
            target: GizmoTarget::UniformObject,
            scale_locked: false,
        }
    }

    fn from_light(light: &CompiledLight, graph: &Graph) -> Self {
        // Lights do not persist a parent matrix of their own. Recover it from
        // the compiled world matrix and the node's own placement.
        let local = graph.node(light.node).map(light_world).unwrap_or(Mat4::IDENTITY);
        Self {
            node: light.node,
            pivot: light.world.transform_point(Vec3::ZERO),
            parent: light.world * local.inverse(),
            world: light.world,
            target: GizmoTarget::UniformObject,
            scale_locked: graph.node(light.node).map(|n| n.b("lock_scale")).unwrap_or(false),
        }
    }

    fn from_model(model: &CompiledModel, graph: &Graph) -> Self {
        let local = graph.node(model.node).map(transform_world).unwrap_or(Mat4::IDENTITY);
        Self {
            node: model.node,
            pivot: model.world.transform_point(Vec3::ZERO),
            parent: model.world * local.inverse(),
            world: model.world,
            target: GizmoTarget::AxesObject,
            scale_locked: graph.node(model.node).map(|n| n.b("lock_scale")).unwrap_or(false),
        }
    }

    /// A VdbIn writes a uniform `scale` and `translate_x/y/z` applied before
    /// the Z-up axis correction, so the gizmo acts in the parent space above
    /// the node. `CompiledVolume::parent` is `scene_parent * local * axis`;
    /// removing the local placement recovers that parent space. The pivot is
    /// the node origin, which is where a fitted volume is centred.
    fn from_volume(volume: &CompiledVolume, graph: &Graph) -> Self {
        let node = graph.node(volume.node);
        let translate = node
            .map(|n| Vec3::new(n.f("translate_x"), n.f("translate_y"), n.f("translate_z")))
            .unwrap_or(Vec3::ZERO);
        let scale = node.map(|n| n.f("scale").max(1.0e-3)).unwrap_or(1.0);
        let local = Mat4::from_trs(translate, Vec3::ZERO, Vec3::splat(scale));
        let axis = if node.map(|n| n.e("coordinate_system")).unwrap_or(0) == 0 {
            Mat4::rotation_x(-90.0)
        } else {
            Mat4::IDENTITY
        };
        let scene_parent = volume.parent * (local * axis).inverse();
        Self {
            node: volume.node,
            // The icon and the gizmo share one pivot: the volume centre in
            // fitted mode, the node origin otherwise.
            pivot: volume_icon_matrix(volume).transform_point(Vec3::ZERO),
            parent: scene_parent,
            world: volume.parent,
            target: GizmoTarget::UniformObject,
            scale_locked: node.map(|n| n.b("lock_scale")).unwrap_or(false),
        }
    }

    /// Global axes are the scene's X/Y/Z; Local axes follow the object's own
    /// world orientation. Knob writes are still converted back into parent
    /// space by `GizmoDrag::parent_axis`.
    fn axis(&self, i: usize, space: TransformSpace) -> Vec3 {
        match space {
            TransformSpace::Global => axis_unit(i),
            TransformSpace::Local => self.world.transform_vector(axis_unit(i)).normalized(),
        }
    }

    fn ring_basis(&self, i: usize, space: TransformSpace) -> (Vec3, Vec3) {
        (self.axis((i + 1) % 3, space), self.axis((i + 2) % 3, space))
    }
}

/// Resolve a picked node to the gizmo that edits it. Every object kind in a
/// scene gets one, so selecting an object in the viewport always shows handles.
fn gizmo_frame_for(plan: &ScenePlan, graph: &Graph, id: NodeId) -> Option<GizmoFrame> {
    let frame = plan.cards
        .iter()
        .find(|c| c.node == id)
        .map(|c| GizmoFrame::from_card(c, graph))
        .or_else(|| {
            plan.transforms
                .iter()
                .find(|t| t.node == id)
                .map(GizmoFrame::from_transform)
        })
        .or_else(|| {
            plan.cameras
                .iter()
                .find(|c| c.node == id)
                .map(GizmoFrame::from_camera)
        })
        .or_else(|| {
            plan.projectors
                .iter()
                .find(|p| p.node == id)
                .map(GizmoFrame::from_projector)
        })
        .or_else(|| {
            plan.lights
                .iter()
                .find(|l| l.node == id)
                .map(|l| GizmoFrame::from_light(l, graph))
        })
        .or_else(|| {
            plan.models
                .iter()
                .find(|m| m.node == id)
                .map(|m| GizmoFrame::from_model(m, graph))
        })
        .or_else(|| {
            // Mesh text edits the same translate/rotate/scale knobs as a 3D
            // Model, so it gets the same per-axis object gizmo.
            plan.texts.iter().find(|t| t.node == id).map(|t| GizmoFrame {
                node: t.node,
                pivot: t.world.transform_point(Vec3::ZERO),
                parent: t.parent,
                world: t.world,
                target: GizmoTarget::AxesObject,
                scale_locked: false,
            })
        })
        .or_else(|| {
            plan.emitters.iter().find(|e| e.node == id).map(|e| GizmoFrame {
                node: e.node,
                pivot: e.parent.transform_point(Vec3::ZERO),
                parent: e.parent,
                world: e.parent,
                target: GizmoTarget::UniformObject,
                scale_locked: false,
            })
        })
        .or_else(|| {
            plan.volumes
                .iter()
                .find(|v| v.node == id)
                .map(|v| GizmoFrame::from_volume(v, graph))
        });
    frame.map(|mut f| {
        if let Some(n) = graph.node(id) {
            f.scale_locked = n.b("lock_scale");
        }
        f
    })
}

/// Depth of a world point from the eye, for screen-size scaling.
fn depth_of(view: &View, p: Vec3) -> f32 {
    (-view.view.transform_point(p).z).max(view.near)
}

/// World-space length of the gizmo arms for a pivot at `pivot`.
fn arm_length(view: &View, rect: Rect, pivot: Vec3) -> f32 {
    view.pixel_at(depth_of(view, pivot), rect) * HANDLE_PX
}

fn draw_gizmo_frame(
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    frame: &GizmoFrame,
    active: Option<Handle>,
    space: TransformSpace,
) {
    let pivot = frame.pivot;
    let Some(origin) = view.screen(pivot, rect) else { return };
    let arm = arm_length(view, rect, pivot);

    // Rotation rings, drawn first so the arrows read on top.
    for i in 0..3 {
        let (u, v) = frame.ring_basis(i, space);
        let radius = arm * 0.78;
        let mut pts = Vec::with_capacity(49);
        for k in 0..=48 {
            let t = k as f32 / 48.0 * std::f32::consts::TAU;
            let p = pivot + (u * t.cos() + v * t.sin()) * radius;
            match view.screen(p, rect) {
                Some(s) => pts.push(s),
                None => {
                    pts.clear();
                    break;
                }
            }
        }
        if pts.len() > 1 {
            let highlight = active == Some(Handle::Rotate(i));
            let stroke = Stroke::new(
                if highlight { 2.5_f32 } else { 1.2_f32 },
                if highlight { Color32::WHITE } else { handle_colour(i) },
            );
            painter.add(egui::Shape::line(pts, stroke));
        }
    }

    // Translation arrows, in the pure X/Y/Z primaries.
    for i in 0..3 {
        let axis = frame.axis(i, space);
        let Some(tip) = view.screen(pivot + axis * arm, rect) else { continue };
        let highlight = active == Some(Handle::Translate(i));
        let stroke = Stroke::new(
            if highlight { 2.5_f32 } else { 1.6_f32 },
            if highlight { Color32::WHITE } else { handle_colour(i) },
        );
        painter.line_segment([origin, tip], stroke);
        painter.circle_filled(tip, if highlight { 6.0 } else { 4.5 }, handle_colour(i));
    }

    // A Transform 3D also has per-axis scale handles, placed on the arrows.
    if frame.target.has_axis_scale() && !frame.scale_locked {
        for i in 0..3 {
            let Some(at) = view.screen(pivot + frame.axis(i, space) * arm * 0.55, rect) else {
                continue;
            };
            let highlight = active == Some(Handle::ScaleAxis(i));
            let colour = if highlight { Color32::WHITE } else { handle_colour(i) };
            let r = if highlight { 7.0 } else { 5.5 };
            painter.rect_filled(
                Rect::from_center_size(at, egui::Vec2::splat(r * 2.0)),
                1.0,
                colour,
            );
        }
    }

    // Uniform scale handle at the pivot. A locked node shows a hollow marker
    // so the still-visible pivot is not mistaken for a draggable scale box.
    if !frame.scale_locked {
        let scale_active = active == Some(Handle::Scale);
        painter.rect_filled(
            Rect::from_center_size(origin, egui::Vec2::splat(if scale_active { 11.0 } else { 9.0 })),
            1.0,
            if scale_active { Color32::WHITE } else { Color32::from_gray(220) },
        );
    } else {
        painter.rect_stroke(
            Rect::from_center_size(origin, egui::Vec2::splat(9.0)),
            1.0,
            Stroke::new(1.0_f32, Color32::from_gray(120)),
        );
    }
}

/// Distance from a point to a segment, in screen space.
fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 < 1e-6 {
        return (p - a).length();
    }
    let t = (((p - a).dot(ab)) / len2).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// Which handle the pointer is over, if any. Scale wins over the arrows because
/// it sits at the centre where all three arms start.
fn hit_gizmo_frame(
    view: &View,
    rect: Rect,
    frame: &GizmoFrame,
    pointer: Pos2,
    space: TransformSpace,
) -> Option<Handle> {
    let pivot = frame.pivot;
    let origin = view.screen(pivot, rect)?;
    if !frame.scale_locked && (pointer - origin).length() <= HANDLE_GRAB_PX {
        return Some(Handle::Scale);
    }
    let arm = arm_length(view, rect, pivot);

    // Per-axis scale boxes sit on the arrows, so they must be tested first.
    if frame.target.has_axis_scale() && !frame.scale_locked {
        for i in 0..3 {
            if let Some(at) = view.screen(pivot + frame.axis(i, space) * arm * 0.55, rect) {
                if (pointer - at).length() <= HANDLE_GRAB_PX {
                    return Some(Handle::ScaleAxis(i));
                }
            }
        }
    }

    for i in 0..3 {
        let axis = frame.axis(i, space);
        if let Some(tip) = view.screen(pivot + axis * arm, rect) {
            if dist_to_segment(pointer, origin, tip) <= HANDLE_GRAB_PX {
                return Some(Handle::Translate(i));
            }
        }
    }

    for i in 0..3 {
        let (u, v) = frame.ring_basis(i, space);
        let radius = arm * 0.78;
        let mut prev: Option<Pos2> = None;
        for k in 0..=48 {
            let t = k as f32 / 48.0 * std::f32::consts::TAU;
            let p = pivot + (u * t.cos() + v * t.sin()) * radius;
            let cur = view.screen(p, rect);
            if let (Some(a), Some(b)) = (prev, cur) {
                if dist_to_segment(pointer, a, b) <= HANDLE_GRAB_PX {
                    return Some(Handle::Rotate(i));
                }
            }
            prev = cur;
        }
    }
    None
}

#[cfg(test)]
fn hit_gizmo(
    graph: &Graph,
    view: &View,
    rect: Rect,
    card: &CompiledCard,
    pointer: Pos2,
) -> Option<Handle> {
    hit_gizmo_frame(view, rect, &GizmoFrame::from_card(card, graph), pointer, TransformSpace::Local)
}

fn begin_drag_frame(
    graph: &Graph,
    view: &View,
    rect: Rect,
    frame: &GizmoFrame,
    handle: Handle,
    pointer: Pos2,
    space: TransformSpace,
) -> GizmoDrag {
    let pivot = frame.pivot;
    let origin = view.screen(pivot, rect).unwrap_or(pointer);
    let axis = match handle {
        Handle::Translate(i) | Handle::Rotate(i) | Handle::ScaleAxis(i) => frame.axis(i, space),
        Handle::Scale => Vec3::ZERO,
    };
    // Knobs are authored in parent space. Capture the dragged world axis in
    // that space once, so a mid-drag toggle cannot change the basis.
    let parent_axis = if axis.length() > 0.0 {
        frame.parent.inverse().transform_vector(axis)
    } else {
        Vec3::ZERO
    };
    let (width, height) = graph
        .node(frame.node)
        .map(|n| (n.f("width"), n.f("height")))
        .unwrap_or((1.0, 1.0));
    let card_depth = graph
        .node(frame.node)
        .map(|n| n.f_or("scale_z", 1.0))
        .unwrap_or(1.0);
    GizmoDrag {
        node: frame.node,
        handle,
        pivot,
        axis,
        parent_axis,
        start_translate: read_axis_params(graph, frame.node, "translate"),
        start_rotate: read_axis_params(graph, frame.node, "rotate"),
        start_size: [width, height],
        start_card_depth: card_depth,
        start_scale: read_axis_params(graph, frame.node, "scale"),
        start_uniform_scale: graph.node(frame.node).map(|n| n.f("scale")).unwrap_or(1.0),
        target: frame.target,
        last_angle: (pointer.y - origin.y).atan2(pointer.x - origin.x),
        accum_degrees: 0.0,
        start_radius: (pointer - origin).length().max(1.0),
        accum: 0.0,
    }
}

#[cfg(test)]
fn begin_drag(
    graph: &Graph,
    view: &View,
    rect: Rect,
    card: &CompiledCard,
    handle: Handle,
    pointer: Pos2,
) -> GizmoDrag {
    begin_drag_frame(
        graph,
        view,
        rect,
        &GizmoFrame::from_card(card, graph),
        handle,
        pointer,
        TransformSpace::Local,
    )
}

fn read_axis_params(graph: &Graph, node: NodeId, prefix: &str) -> [f32; 3] {
    let Some(n) = graph.node(node) else { return [0.0; 3] };
    [
        n.f(&format!("{prefix}_x")),
        n.f(&format!("{prefix}_y")),
        n.f(&format!("{prefix}_z")),
    ]
}

/// Write one gizmo-dragged float and, when AutoKey is on or the control is
/// already animated, place a key at the current frame. This mirrors the 2D
/// viewer gizmos: dragging a 3D handle is an ordinary parameter edit, not a
/// privileged side channel that silently bypasses animation.
fn set_f_if_changed(
    node: &mut Node,
    key: &str,
    value: f32,
    frame: i32,
    auto_key: bool,
) -> bool {
    let Some(p) = node.param_mut(key) else { return false };
    if (p.value.as_f32() - value).abs() < 1e-6 {
        return false;
    }
    let before = p.value.clone();
    p.value = Value::Float(value);
    let _ = crate::ui::params::auto_key_edit(p, frame, auto_key, &before);
    true
}

fn apply_drag_frame_keyed(
    state: &mut Viewport3D,
    graph: &mut Graph,
    view: &View,
    rect: Rect,
    pointer: Pos2,
    delta: egui::Vec2,
    frame: i32,
    auto_key: bool,
    fine: bool,
) -> bool {
    let Some(drag) = state.drag.as_mut() else { return false };
    let Some(node) = graph.node_mut(drag.node) else { return false };
    let mut changed = false;
    let speed = if fine { FINE_DRAG_FACTOR } else { 1.0 };

    match drag.handle {
        Handle::Translate(_) => {
            // Convert the pointer travel into world units along the axis.
            let origin = view.screen(drag.pivot, rect);
            let tip = view.screen(drag.pivot + drag.axis, rect);
            let pixels_per_unit = match (origin, tip) {
                (Some(a), Some(b)) => (b - a).length(),
                _ => 0.0,
            };
            // An axis pointing at the camera projects to almost nothing; a
            // small floor used to turn one pixel into tens of world units.
            // 12 px/unit keeps a foreshortened arrow usable instead of explosive.
            let pixels_per_unit = pixels_per_unit.max(12.0);
            let dir = match (origin, tip) {
                (Some(a), Some(b)) if (b - a).length() > 0.5 => (b - a).normalized(),
                _ => egui::Vec2::new(0.0, -1.0),
            };
            // Cap one frame's travel so a pointer warp cannot teleport the
            // object, then apply the Shift fine factor.
            let step = delta.dot(dir).clamp(-120.0, 120.0) * speed;
            drag.accum += step;
            let amount = drag.accum / pixels_per_unit;
            let parent = [drag.parent_axis.x, drag.parent_axis.y, drag.parent_axis.z];
            for axis in 0..3 {
                // Only axes with a real parent-space component are driven by
                // this handle. A zero `amount` must still be written so the
                // drag can return exactly to its starting values.
                if parent[axis].abs() < 1e-9 {
                    continue;
                }
                let shift = parent[axis] * amount;
                changed |= set_f_if_changed(
                    node,
                    &format!("translate_{}", axis_name(axis)),
                    drag.start_translate[axis] + shift,
                    frame,
                    auto_key,
                );
            }
        }
        Handle::Rotate(_) => {
            let origin = view.screen(drag.pivot, rect).unwrap_or(pointer);
            // Very close to the pivot the angle is noise. Keep the previous
            // sample and wait until the pointer is back on the ring.
            if (pointer - origin).length() < ROTATION_MIN_RADIUS_PX {
                return changed;
            }
            let angle = (pointer.y - origin.y).atan2(pointer.x - origin.x);
            let mut d = angle - drag.last_angle;
            d = ((d + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU))
                - std::f32::consts::PI;
            drag.last_angle = angle;
            // Accumulating the per-frame delta keeps a full turn continuous
            // across the ±180° seam while still landing exactly on the value
            // implied by the drag.
            drag.accum_degrees += d.to_degrees() * speed;
            // Dragging clockwise on screen rotates the opposite way when the
            // axis points at the viewer.
            let toward = drag.axis.dot((view.eye - drag.pivot).normalized()) > 0.0;
            let sign = if toward { -1.0 } else { 1.0 };
            let degrees = drag.accum_degrees * sign;
            let parent = [drag.parent_axis.x, drag.parent_axis.y, drag.parent_axis.z];
            let length = parent.iter().map(|v| v * v).sum::<f32>().sqrt();
            if length > 1e-6 {
                for axis in 0..3 {
                    let value = drag.start_rotate[axis] + parent[axis] / length * degrees;
                    changed |= set_f_if_changed(
                        node,
                        &format!("rotate_{}", axis_name(axis)),
                        value,
                        frame,
                        auto_key,
                    );
                }
            }
        }
        Handle::Scale => {
            if node.b("lock_scale") {
                return changed;
            }
            let origin = view.screen(drag.pivot, rect).unwrap_or(pointer);
            let radius = (pointer - origin).length().max(1.0);
            // Exponential interpolation gives Shift the same fine control at
            // any radius, without changing the 1:1 default.
            let ratio = (radius / drag.start_radius).clamp(0.02, 50.0);
            let factor = ratio.powf(speed);
            match drag.target {
                GizmoTarget::Transform | GizmoTarget::AxesObject => {
                    for i in 0..3 {
                        changed |= set_f_if_changed(
                            node,
                            &format!("scale_{}", axis_name(i)),
                            drag.start_scale[i] * factor,
                            frame,
                            auto_key,
                        );
                    }
                }
                GizmoTarget::UniformObject => {
                    changed |= set_f_if_changed(
                        node,
                        "scale",
                        drag.start_uniform_scale * factor,
                        frame,
                        auto_key,
                    );
                }
                GizmoTarget::Card => {
                    changed |= set_f_if_changed(
                        node,
                        "width",
                        drag.start_size[0] * factor,
                        frame,
                        auto_key,
                    );
                    changed |= set_f_if_changed(
                        node,
                        "height",
                        drag.start_size[1] * factor,
                        frame,
                        auto_key,
                    );
                    if node.b("uniform_scale") {
                        changed |= set_f_if_changed(
                            node,
                            "scale_z",
                            drag.start_card_depth * factor,
                            frame,
                            auto_key,
                        );
                    }
                }
            }
        }
        Handle::ScaleAxis(_) => {
            if node.b("lock_scale") || !drag.target.has_axis_scale() {
                return changed;
            }
            let origin = view.screen(drag.pivot, rect).unwrap_or(pointer);
            let radius = (pointer - origin).length().max(1.0);
            let ratio = (radius / drag.start_radius).clamp(0.02, 50.0);
            let factor = ratio.powf(speed);
            let parent = [drag.parent_axis.x, drag.parent_axis.y, drag.parent_axis.z];
            let Some(axis) = (0..3).max_by(|a, b| parent[*a].abs().total_cmp(&parent[*b].abs())) else {
                return changed;
            };
            if parent[axis].abs() < 1e-6 {
                return changed;
            }
            let value = drag.start_scale[axis] * factor;
            if node.kind == NodeKind::Model3D && node.b("uniform_scale") {
                for i in 0..3 {
                    changed |= set_f_if_changed(
                        node,
                        &format!("scale_{}", axis_name(i)),
                        value,
                        frame,
                        auto_key,
                    );
                }
            } else {
                changed |= set_f_if_changed(
                    node,
                    &format!("scale_{}", axis_name(axis)),
                    value,
                    frame,
                    auto_key,
                );
            }
        }
    }
    changed
}

/// Test-only shim: a plain drag stays unkeyed unless a test opts into the
/// keyed path explicitly.
#[cfg(test)]
fn apply_drag_frame(
    state: &mut Viewport3D,
    graph: &mut Graph,
    view: &View,
    rect: Rect,
    pointer: Pos2,
    delta: egui::Vec2,
) -> bool {
    apply_drag_frame_keyed(state, graph, view, rect, pointer, delta, 0, false, false)
}

#[cfg(test)]
fn apply_drag(
    state: &mut Viewport3D,
    graph: &mut Graph,
    view: &View,
    rect: Rect,
    pointer: Pos2,
    delta: egui::Vec2,
) -> bool {
    apply_drag_frame(state, graph, view, rect, pointer, delta)
}

fn axis_name(i: usize) -> &'static str {
    match i {
        0 => "x",
        1 => "y",
        _ => "z",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::scene::compile;
    use egui::Vec2;
    use crate::model::{Graph, NodeKind, Value};

    #[test]
    fn mouse_buttons_map_to_one_navigation_gesture() {
        assert_eq!(navigation_gesture(false, false), NavigationGesture::None);
        assert_eq!(navigation_gesture(true, false), NavigationGesture::Orbit);
        assert_eq!(navigation_gesture(false, true), NavigationGesture::Pan);
        // Both held: middle wins, so panning is always reachable.
        assert_eq!(navigation_gesture(true, true), NavigationGesture::Pan);
    }

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    fn rect() -> Rect {
        Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(400.0, 300.0))
    }

    #[test]
    fn camera_and_light_icons_are_selectable() {
        use crate::model::Value;

        let mut g = Graph::new();
        let scene = g.add_node_named(NodeKind::Scene3D, "Scene", [0.0, 0.0]);
        let cam = g.add_node_named(NodeKind::Camera3D, "Cam", [0.0, 0.0]);
        let light = g.add_node_named(NodeKind::Light3D, "Key", [0.0, 0.0]);
        if let Some(n) = g.node_mut(cam) {
            n.param_mut("translate_z").unwrap().value = Value::Float(2.0);
        }
        if let Some(n) = g.node_mut(light) {
            n.param_mut("translate_x").unwrap().value = Value::Float(2.0);
        }
        g.node_mut(scene).unwrap().inputs = vec![Some(cam), Some(light), None];
        let plan = compile(&g, Some(scene), None);

        let state = Viewport3D::default();
        let view = state.orbit_view(4.0 / 3.0);
        for (node, origin) in [
            (cam, plan.cameras[0].camera.position()),
            (light, plan.lights[0].world.transform_point(Vec3::ZERO)),
        ] {
            let at = view.screen(origin, rect()).unwrap();
            assert_eq!(pick_icon(&plan, &view, rect(), at), Some(node));
        }
        assert_eq!(pick_icon(&plan, &view, rect(), Pos2::new(399.0, 299.0)), None);
    }

    #[test]
    fn every_picked_scene_object_gets_a_gizmo() {
        let mut g = Graph::new();
        let scene = g.add_node_named(NodeKind::Scene3D, "Scene", [0.0, 0.0]);
        let card = g.add_node_named(NodeKind::Card3D, "Card", [0.0, 0.0]);
        let cam = g.add_node_named(NodeKind::Camera3D, "Cam", [0.0, 0.0]);
        let light = g.add_node_named(NodeKind::Light3D, "Key", [0.0, 0.0]);
        let rig = g.add_node_named(NodeKind::Transform3D, "Rig", [0.0, 0.0]);
        let model = g.add_node_named(NodeKind::Model3D, "Cube", [0.0, 0.0]);
        if let Some(n) = g.node_mut(model) {
            let path = n.params.iter_mut().find(|p| p.key == "model_path").unwrap();
            path.value = Value::Text("Comps/SampleCube.glb".into());
        }
        g.node_mut(cam).unwrap().set_f("translate_z", 2.0);
        g.node_mut(rig).unwrap().set_f("translate_x", 4.0);
        g.connect(card, rig, 0).unwrap();
        g.connect(cam, scene, 0).unwrap();
        g.connect(light, scene, 1).unwrap();
        g.connect(rig, scene, 2).unwrap();
        g.connect(model, scene, 3).unwrap();
        let plan = compile(&g, Some(scene), None);

        for id in [card, cam, light, rig, model] {
            assert!(gizmo_frame_for(&plan, &g, id).is_some(), "missing gizmo for {id:?}");
        }
        let cam_frame = gizmo_frame_for(&plan, &g, cam).unwrap();
        assert!(close(cam_frame.pivot.z, 2.0, 1e-5), "{:?}", cam_frame.pivot);
        assert_eq!(cam_frame.target, GizmoTarget::UniformObject);
        assert_eq!(gizmo_frame_for(&plan, &g, light).unwrap().target, GizmoTarget::UniformObject);
        assert_eq!(gizmo_frame_for(&plan, &g, rig).unwrap().target, GizmoTarget::Transform);
        assert_eq!(gizmo_frame_for(&plan, &g, model).unwrap().target, GizmoTarget::AxesObject);
    }

    #[test]
    fn camera_gizmo_scale_writes_the_camera_scale_knob() {
        let mut g = Graph::new();
        let cam = g.add_node_named(NodeKind::Camera3D, "Cam", [0.0, 0.0]);
        let plan = compile(&g, Some(cam), None);
        let frame = GizmoFrame::from_camera(&plan.cameras[0]);
        let (mut state, view, r) = rig();
        let origin = view.screen(frame.pivot, r).unwrap();
        let start = Pos2::new(origin.x + 20.0, origin.y);
        state.drag = Some(begin_drag_frame(&g, &view, r, &frame, Handle::Scale, start, TransformSpace::Local));
        let end = Pos2::new(origin.x + 40.0, origin.y);
        assert!(apply_drag_frame(&mut state, &mut g, &view, r, end, egui::Vec2::ZERO));
        assert!(close(g.node(cam).unwrap().f("scale"), 2.0, 1e-4));
    }

    #[test]
    fn locked_scale_removes_the_gizmo_scale_handle() {
        let mut g = Graph::new();
        let cam = g.add_node_named(NodeKind::Camera3D, "Cam", [0.0, 0.0]);
        g.node_mut(cam).unwrap().param_mut("lock_scale").unwrap().value = Value::Bool(true);
        let plan = compile(&g, Some(cam), None);
        let frame = gizmo_frame_for(&plan, &g, cam).unwrap();
        assert!(frame.scale_locked);
        let (_, view, r) = rig();
        let origin = view.screen(frame.pivot, r).unwrap();
        assert_ne!(hit_gizmo_frame(&view, r, &frame, origin, TransformSpace::Local), Some(Handle::Scale));
    }

    #[test]
    fn camera_gizmo_follows_the_transform_rig_above_it() {
        let mut g = Graph::new();
        let scene = g.add_node_named(NodeKind::Scene3D, "Scene", [0.0, 0.0]);
        let cam = g.add_node_named(NodeKind::Camera3D, "Cam", [0.0, 0.0]);
        let rig = g.add_node_named(NodeKind::Transform3D, "Rig", [0.0, 0.0]);
        g.node_mut(rig).unwrap().set_f("translate_x", 5.0);
        g.connect(cam, rig, 0).unwrap();
        g.connect(rig, scene, 0).unwrap();
        let plan = compile(&g, Some(scene), None);
        let frame = gizmo_frame_for(&plan, &g, cam).unwrap();
        assert!(close(frame.pivot.x, 5.0, 1e-5), "{:?}", frame.pivot);
        assert!(close(frame.axis(0, TransformSpace::Local).x, 1.0, 1e-5), "{:?}", frame.axis(0, TransformSpace::Local));
    }

    #[cfg(feature = "vdb-preview")]
    #[test]
    fn volume_gizmo_moves_and_scales_the_vdb_node() {
        let mut g = Graph::new();
        let scene = g.add_node_named(NodeKind::Scene3D, "Scene", [0.0, 0.0]);
        let vdb = g.add_node_named(NodeKind::VdbIn, "Smoke", [0.0, 0.0]);
        if let Some(n) = g.node_mut(vdb) {
            n.param_mut("vdb_placement").unwrap().value = Value::Enum(2);
            n.param_mut("vdb_fit_size").unwrap().value = Value::Float(4.0);
        }
        g.connect(vdb, scene, 1).unwrap();
        let plan = compile(&g, Some(scene), None);
        let frame = gizmo_frame_for(&plan, &g, vdb).expect("volume has a gizmo");
        assert_eq!(frame.target, GizmoTarget::UniformObject);
        assert!(frame.pivot.length() < 1e-5, "fitted volume pivots on its centre: {:?}", frame.pivot);

        let (mut state, view, r) = rig();
        let arm = arm_length(&view, r, frame.pivot);
        let tip = view.screen(frame.pivot + frame.axis(0, TransformSpace::Local) * arm, r).unwrap();
        state.drag = Some(begin_drag_frame(
            &g,
            &view,
            r,
            &frame,
            Handle::Translate(0),
            tip,
            TransformSpace::Local,
        ));
        apply_drag(&mut state, &mut g, &view, r, tip + egui::Vec2::new(40.0, 0.0), egui::Vec2::new(40.0, 0.0));
        let x = g.node(vdb).unwrap().f("translate_x");
        assert!(x > 0.0, "dragging right should move the volume +X, got {x}");
        assert_eq!(g.node(vdb).unwrap().f("scale"), 1.0, "translation leaves scale alone");

        // Uniform scale handle writes the single Scale knob.
        let origin = view.screen(frame.pivot, r).unwrap();
        let start = Pos2::new(origin.x + 20.0, origin.y);
        state.drag = Some(begin_drag_frame(
            &g,
            &view,
            r,
            &frame,
            Handle::Scale,
            start,
            TransformSpace::Local,
        ));
        let end = Pos2::new(origin.x + 40.0, origin.y);
        assert!(apply_drag_frame(&mut state, &mut g, &view, r, end, egui::Vec2::ZERO));
        assert!(close(g.node(vdb).unwrap().f("scale"), 2.0, 1e-4), "{}", g.node(vdb).unwrap().f("scale"));

        // A rig above the volume moves the gizmo pivot with it.
        g.node_mut(vdb).unwrap().param_mut("translate_x").unwrap().value = Value::Float(0.0);
        let rigged = g.add_node_named(NodeKind::Transform3D, "Rig", [0.0, 0.0]);
        g.node_mut(rigged).unwrap().set_f("translate_x", 5.0);
        g.connect(vdb, rigged, 0).unwrap();
        g.connect(rigged, scene, 1).unwrap();
        let plan = compile(&g, Some(scene), None);
        let moved = gizmo_frame_for(&plan, &g, vdb).unwrap();
        assert!(close(moved.pivot.x, 5.0, 1e-5), "{:?}", moved.pivot);
    }

    #[test]
    fn the_orbit_camera_looks_at_its_target() {
        let state = Viewport3D { distance: 10.0, ..Viewport3D::default() };
        let view = state.orbit_view(4.0 / 3.0);
        // The target lands in the middle of the frame.
        let ndc = view.project(state.target).unwrap();
        assert!(close(ndc[0], 0.0, 1e-5), "{ndc:?}");
        assert!(close(ndc[1], 0.0, 1e-5), "{ndc:?}");
        // The eye sits `distance` away from it.
        assert!(close((view.eye - state.target).length(), 10.0, 1e-4));
    }

    #[test]
    fn orbit_pitch_moves_the_eye_above_and_below() {
        let mut state = Viewport3D { distance: 10.0, yaw_deg: 0.0, ..Viewport3D::default() };

        state.pitch_deg = 0.0;
        assert!(close(state.orbit_view(1.0).eye.y, 0.0, 1e-4));

        state.pitch_deg = 45.0;
        assert!(state.orbit_view(1.0).eye.y > 6.9, "should rise above the target");

        state.pitch_deg = -45.0;
        assert!(state.orbit_view(1.0).eye.y < -6.9, "should drop below the target");
    }

    #[test]
    fn orbit_yaw_rotates_around_the_target() {
        let mut state = Viewport3D { distance: 10.0, pitch_deg: 0.0, ..Viewport3D::default() };
        state.yaw_deg = 0.0;
        let front = state.orbit_view(1.0).eye;
        assert!(close(front.z, 10.0, 1e-4), "{front:?}");
        state.yaw_deg = 90.0;
        let side = state.orbit_view(1.0).eye;
        assert!(close(side.x, 10.0, 1e-4), "{side:?}");
        assert!(close(side.z, 0.0, 1e-4), "{side:?}");
    }

    #[test]
    fn projection_maps_the_frame_edges_to_the_screen_edges() {
        let state = Viewport3D { distance: 10.0, yaw_deg: 0.0, pitch_deg: 0.0, ..Viewport3D::default() };
        let aspect = 4.0 / 3.0;
        let view = state.orbit_view(aspect);
        let r = rect();
        let tan_y = view.tan_y;
        let tan_x = view.tan_x;
        let d = 10.0;

        let centre = view.screen(Vec3::ZERO, r).unwrap();
        assert!(close(centre.x, r.center().x, 1e-3), "{centre:?}");
        assert!(close(centre.y, r.center().y, 1e-3), "{centre:?}");

        // A point on the right frustum edge lands on the right pixel edge.
        let right = view.screen(Vec3::new(tan_x * d, 0.0, 0.0), r).unwrap();
        assert!(close(right.x, r.right(), 1e-2), "{right:?}");
        let top = view.screen(Vec3::new(0.0, tan_y * d, 0.0), r).unwrap();
        assert!(close(top.y, r.top(), 1e-2), "{top:?}");
    }

    #[test]
    fn points_behind_the_camera_do_not_project() {
        let state = Viewport3D { distance: 10.0, yaw_deg: 0.0, pitch_deg: 0.0, ..Viewport3D::default() };
        let view = state.orbit_view(1.0);
        // The camera sits at z = +10 looking towards -Z, so +Z of it is behind.
        assert!(view.project(Vec3::new(0.0, 0.0, 20.0)).is_none());
        assert!(view.project(Vec3::new(0.0, 0.0, 0.0)).is_some());
    }

    #[test]
    fn a_card_at_the_target_picks_under_the_centre() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        g.node_mut(card).unwrap().set_f("width", 4.0);
        g.node_mut(card).unwrap().set_f("height", 4.0);
        let plan = compile(&g, Some(card), None);

        let state = Viewport3D { distance: 10.0, yaw_deg: 0.0, pitch_deg: 0.0, ..Viewport3D::default() };
        let view = state.orbit_view(4.0 / 3.0);
        let r = rect();
        assert_eq!(pick_card(&plan, &view, r, r.center()), Some(card));
        // Well outside the quad, nothing is picked.
        assert_eq!(pick_card(&plan, &view, r, Pos2::new(2.0, 2.0)), None);
    }

    #[test]
    fn the_nearer_card_wins_a_pick() {
        let mut g = Graph::new();
        let near = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        g.node_mut(near).unwrap().set_f("width", 6.0);
        g.node_mut(near).unwrap().set_f("height", 6.0);
        g.node_mut(near).unwrap().set_f("translate_z", 3.0);
        let far = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        g.node_mut(far).unwrap().set_f("width", 6.0);
        g.node_mut(far).unwrap().set_f("height", 6.0);
        g.node_mut(far).unwrap().set_f("translate_z", -3.0);

        let merge = g.add_node(NodeKind::Merge, [0.0, 0.0]);
        g.connect(near, merge, 0).unwrap();
        g.connect(far, merge, 1).unwrap();

        let plan = compile(&g, Some(merge), None);
        assert_eq!(plan.cards.len(), 2);
        let state = Viewport3D { distance: 10.0, yaw_deg: 0.0, pitch_deg: 0.0, ..Viewport3D::default() };
        let view = state.orbit_view(4.0 / 3.0);
        let r = rect();
        assert_eq!(pick_card(&plan, &view, r, r.center()), Some(near));
    }

    #[test]
    fn quad_containment_handles_both_windings() {
        let a = Pos2::new(0.0, 0.0);
        let b = Pos2::new(10.0, 0.0);
        let c = Pos2::new(10.0, 10.0);
        let d = Pos2::new(0.0, 10.0);
        assert!(point_in_quad(&[a, b, c, d], Pos2::new(5.0, 5.0)));
        // Reversed winding must behave the same.
        assert!(point_in_quad(&[d, c, b, a], Pos2::new(5.0, 5.0)));
        assert!(!point_in_quad(&[a, b, c, d], Pos2::new(15.0, 5.0)));
        assert!(!point_in_quad(&[a, b, c, d], Pos2::new(-1.0, 5.0)));
    }

    #[test]
    fn framing_a_scene_fits_all_its_cards() {
        let mut g = Graph::new();
        let a = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        g.node_mut(a).unwrap().set_f("translate_x", -8.0);
        g.node_mut(a).unwrap().set_f("width", 2.0);
        g.node_mut(a).unwrap().set_f("height", 2.0);
        let b = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        g.node_mut(b).unwrap().set_f("translate_x", 8.0);
        g.node_mut(b).unwrap().set_f("width", 2.0);
        g.node_mut(b).unwrap().set_f("height", 2.0);
        let merge = g.add_node(NodeKind::Merge, [0.0, 0.0]);
        g.connect(a, merge, 0).unwrap();
        g.connect(b, merge, 1).unwrap();
        let plan = compile(&g, Some(merge), None);

        let mut state = Viewport3D::default();
        state.frame(&plan);
        // The pivot is between the two cards, and every card projects inside
        // the frame from there.
        assert!(close(state.target.x, 0.0, 1e-3), "{:?}", state.target);
        let view = state.orbit_view(4.0 / 3.0);
        let r = rect();
        for card in &plan.cards {
            for c in unit_quad_corners() {
                let ndc = view.project(card.world.transform_point(c)).unwrap();
                assert!(ndc[0].abs() <= 1.0 && ndc[1].abs() <= 1.0, "{ndc:?}");
            }
        }
        assert!(r.is_positive());
    }

    #[test]
    fn paired_coplanar_triangles_become_a_quad_outline() {
        let pts = [Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y];
        let quad = quad_from_triangles((0, 1, 2), (0, 2, 3), &pts)
            .expect("a split square should become one quad");
        assert_eq!(quad, [0, 1, 2, 3]);

        let bent = [Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 1.0), Vec3::Y];
        assert!(
            quad_from_triangles((0, 1, 2), (0, 2, 3), &bent).is_none(),
            "a non-planar pair must keep its triangle edges"
        );
    }

    #[test]
    fn grid_is_a_centred_twenty_by_twenty_square() {
        assert_eq!(GRID_CELLS, 20);
        assert_eq!(GRID_STEP, 1.0);
        assert_eq!(GRID_HALF, 10.0);
        let mut lines = Vec::new();
        for i in 0..=GRID_CELLS {
            lines.push(-GRID_HALF + i as f32 * GRID_STEP);
        }
        assert_eq!(lines.len(), 21, "20 divisions have 21 boundary lines");
        assert!(close(lines[0], -10.0, 1e-6));
        assert!(close(lines[20], 10.0, 1e-6));
        assert!(close(lines[10], 0.0, 1e-6), "world origin must be a grid line");
    }

    #[test]
    fn a_scene_camera_drives_the_view_when_selected() {
        let mut g = Graph::new();
        let cam = g.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        g.node_mut(cam).unwrap().set_f("translate_z", 25.0);
        let plan = compile(&g, None, Some(cam));

        let mut state = Viewport3D::default();
        assert!(state.camera_view(&plan, 1.0).is_none(), "orbit by default");
        state.look_through = Some(cam);
        let view = state.view(&plan, 1.0);
        assert!(close(view.eye.z, 25.0, 1e-4), "{:?}", view.eye);
    }

    #[test]
    fn cam_preset_looks_through_the_selected_camera() {
        let mut g = Graph::new();
        let cam = g.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        g.node_mut(cam).unwrap().set_f("translate_z", 25.0);
        let plan = compile(&g, None, Some(cam));

        let mut state = Viewport3D::default();
        state.look_through = Some(cam);
        let view = state.preset_view(&plan, ViewPreset::Cam, 1.0);
        assert!(close(view.eye.z, 25.0, 1e-4), "{:?}", view.eye);
        assert!(view.ortho.is_none(), "perspective camera stays perspective");
        assert!(state.through_camera(ViewPreset::Cam, &plan));
    }

    #[test]
    fn cam_preset_falls_back_to_a_scene_camera_without_look_through() {
        let mut g = Graph::new();
        let cam = g.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        g.node_mut(cam).unwrap().set_f("translate_x", 7.0);
        let plan = compile(&g, None, Some(cam));

        let state = Viewport3D::default();
        let view = state.preset_view(&plan, ViewPreset::Cam, 1.0);
        assert!(close(view.eye.x, 7.0, 1e-4), "{:?}", view.eye);
        assert_ne!(view.eye, state.orbit_view(1.0).eye);
    }

    #[test]
    fn cam_preset_without_any_camera_falls_back_to_orbit() {
        let plan = ScenePlan::default();
        let state = Viewport3D::default();
        let view = state.preset_view(&plan, ViewPreset::Cam, 1.0);
        assert_eq!(view.eye, state.orbit_view(1.0).eye);
        assert!(!state.through_camera(ViewPreset::Cam, &plan));
    }

    #[test]
    fn right_click_preset_choices_are_per_pane_and_layout_resets_them() {
        let mut state = Viewport3D::default();
        assert_eq!(state.preset_for_pane(0), ViewPreset::Persp);
        state.set_pane_preset(0, ViewPreset::Cam);
        state.set_pane_preset(1, ViewPreset::Top);
        assert_eq!(state.preset_for_pane(0), ViewPreset::Cam);
        assert_eq!(state.preset_for_pane(1), ViewPreset::Top);

        state.layout = ViewLayout::Four;
        state.pane_overrides = [None; 4];
        assert_eq!(state.preset_for_pane(0), ViewPreset::Top);
        assert_eq!(state.preset_for_pane(1), ViewPreset::Persp);
        assert_eq!(state.preset_for_pane(2), ViewPreset::Front);
        assert_eq!(state.preset_for_pane(3), ViewPreset::Side);

        state.set_pane_preset(2, ViewPreset::Cam);
        assert_eq!(state.preset_for_pane(2), ViewPreset::Cam);
        assert_eq!(state.preset_for_pane(3), ViewPreset::Side);

        // Switching back to a single view through set_layout (the shared path
        // used by the 3D and image Viewer menus) clears per-pane overrides.
        state.set_layout(ViewLayout::Single);
        assert_eq!(state.layout, ViewLayout::Single);
        assert_eq!(state.pane_overrides, [None; 4]);
        assert_eq!(state.preset_for_pane(0), ViewPreset::Persp);
    }

    /// Looking through an orthographic camera must not shrink distant cards and
    /// must frame the height the camera asks for.
    #[test]
    fn looking_through_an_orthographic_camera_keeps_scale() {
        let mut g = Graph::new();
        let cam = g.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        {
            let n = g.node_mut(cam).unwrap();
            n.set_f("translate_z", 20.0);
            n.param_mut("projection").unwrap().value = crate::model::Value::Int(1);
            n.set_f("ortho_height", 10.0);
        }
        let plan = compile(&g, None, Some(cam));
        let mut state = Viewport3D::default();
        state.look_through = Some(cam);
        let view = state.view(&plan, 1.0);
        assert!(view.ortho.is_some(), "orthographic look-through must not be a pinhole");

        // A card at the frame's top edge and the same card further away land on
        // the same screen row.
        let near = view.project(Vec3::new(0.0, 5.0, 15.0)).unwrap();
        let far = view.project(Vec3::new(0.0, 5.0, -5.0)).unwrap();
        assert!(close(near[1], 1.0, 1e-4), "{near:?}");
        assert!(close(far[1], 1.0, 1e-4), "{far:?}");

        // Pixel size does not depend on depth either.
        let r = rect();
        assert!(close(view.pixel_at(2.0, r), view.pixel_at(50.0, r), 1e-6));
    }

    /// Build a front-on orbit view and the single card in `plan`.
    fn rig() -> (Viewport3D, View, Rect) {
        let state = Viewport3D {
            distance: 10.0,
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            ..Viewport3D::default()
        };
        let view = state.orbit_view(4.0 / 3.0);
        (state, view, rect())
    }

    #[test]
    fn gizmo_drag_is_reported_as_interaction() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let plan = compile(&g, Some(card), None);
        let (mut state, view, r) = rig();
        assert!(!state.is_interacting());

        let c = &plan.cards[0];
        let tip = view
            .screen(card_pivot(c) + card_axis(c, 0) * arm_length(&view, r, card_pivot(c)), r)
            .unwrap();
        state.drag = Some(begin_drag(&g, &view, r, c, Handle::Translate(0), tip));
        assert!(state.is_interacting());

        state.drag = None;
        assert!(!state.is_interacting());
    }

    #[test]
    fn the_x_arrow_is_grabbable_at_its_tip() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let plan = compile(&g, Some(card), None);
        let (_, view, r) = rig();
        let c = &plan.cards[0];
        let pivot = card_pivot(c);
        let arm = arm_length(&view, r, pivot);

        let tip = view.screen(pivot + card_axis(c, 0) * arm, r).unwrap();
        assert_eq!(hit_gizmo(&g, &view, r, c, tip), Some(Handle::Translate(0)));

        // The pivot itself is the scale handle.
        let centre = view.screen(pivot, r).unwrap();
        assert_eq!(hit_gizmo(&g, &view, r, c, centre), Some(Handle::Scale));

        // A corner of the view grabs nothing.
        assert_eq!(hit_gizmo(&g, &view, r, c, Pos2::new(2.0, 2.0)), None);
    }

    #[test]
    fn card_uniform_scale_drag_writes_depth_too() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        if let Some(n) = g.node_mut(card) {
            n.param_mut("uniform_scale").unwrap().value = Value::Bool(true);
            n.param_mut("scale_z").unwrap().value = Value::Float(2.0);
        }
        let plan = compile(&g, Some(card), None);
        let (mut state, view, r) = rig();
        let c = &plan.cards[0];
        let pivot = card_pivot(c);
        let start = view.screen(pivot, r).unwrap() + egui::Vec2::new(40.0, 0.0);

        state.drag = Some(begin_drag(&g, &view, r, c, Handle::Scale, start));
        let moved = start + egui::Vec2::new(40.0, 0.0);
        apply_drag(&mut state, &mut g, &view, r, moved, egui::Vec2::new(40.0, 0.0));

        let n = g.node(card).unwrap();
        assert!((n.f("width") - 2.0).abs() < 1e-5, "width: {}", n.f("width"));
        assert!((n.f("height") - 2.0).abs() < 1e-5, "height: {}", n.f("height"));
        assert!((n.f("scale_z") - 4.0).abs() < 1e-5, "depth: {}", n.f("scale_z"));
    }

    #[test]
    fn dragging_the_x_arrow_moves_the_card_along_x() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let plan = compile(&g, Some(card), None);
        let (mut state, view, r) = rig();
        let c = &plan.cards[0];
        let pivot = card_pivot(c);
        let arm = arm_length(&view, r, pivot);
        let tip = view.screen(pivot + card_axis(c, 0) * arm, r).unwrap();

        state.drag = Some(begin_drag(&g, &view, r, c, Handle::Translate(0), tip));
        // Drag right: world +X projects to screen +X with this camera.
        let moved = tip + egui::Vec2::new(40.0, 0.0);
        apply_drag(&mut state, &mut g, &view, r, moved, egui::Vec2::new(40.0, 0.0));
        let x = g.node(card).unwrap().f("translate_x");
        assert!(x > 0.0, "dragging right should move +X, got {x}");

        // Dragging back to the origin restores the starting value.
        apply_drag(&mut state, &mut g, &view, r, tip, egui::Vec2::new(-40.0, 0.0));
        let x = g.node(card).unwrap().f("translate_x");
        assert!(x.abs() < 1e-3, "the drag is absolute, so it should return to 0: {x}");
    }

    #[test]
    fn a_twelve_pixel_miss_still_grabs_a_gizmo_arm() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let plan = compile(&g, Some(card), None);
        let (_, view, r) = rig();
        let c = &plan.cards[0];
        let arm = arm_length(&view, r, card_pivot(c));
        let tip = view.screen(card_pivot(c) + card_axis(c, 0) * arm, r).unwrap();
        assert_eq!(
            hit_gizmo(&g, &view, r, c, tip + egui::Vec2::new(0.0, 12.0)),
            Some(Handle::Translate(0))
        );
    }

    #[test]
    fn shift_slows_gizmo_translation_and_rotation() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let plan = compile(&g, Some(card), None);
        let (mut state, view, r) = rig();
        let c = &plan.cards[0];
        let arm = arm_length(&view, r, card_pivot(c));
        let tip = view.screen(card_pivot(c) + card_axis(c, 0) * arm, r).unwrap();

        state.drag = Some(begin_drag(&g, &view, r, c, Handle::Translate(0), tip));
        apply_drag_frame_keyed(
            &mut state, &mut g, &view, r, tip + egui::Vec2::new(40.0, 0.0),
            egui::Vec2::new(40.0, 0.0), 0, false, true,
        );
        let fine_x = g.node(card).unwrap().f("translate_x");
        assert!(fine_x > 0.0 && fine_x < 1.0, "Shift should move a few units: {fine_x}");

        let origin = view.screen(card_pivot(c), r).unwrap();
        let start = Pos2::new(origin.x + 40.0, origin.y);
        state.drag = Some(begin_drag(&g, &view, r, c, Handle::Rotate(1), start));
        apply_drag_frame_keyed(
            &mut state, &mut g, &view, r,
            Pos2::new(origin.x, origin.y + 40.0), egui::Vec2::ZERO, 0, false, true,
        );
        let rot = g.node(card).unwrap().f("rotate_y");
        assert!(rot > 0.0 && rot < 20.0, "Shift should give fine rotation: {rot}");
    }

    #[test]
    fn rotation_accumulates_across_the_angle_seam() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let plan = compile(&g, Some(card), None);
        let (mut state, view, r) = rig();
        let pivot = card_pivot(&plan.cards[0]);
        let origin = view.screen(pivot, r).unwrap();
        let before = (179.0_f32).to_radians();
        state.drag = Some(GizmoDrag {
            node: card,
            handle: Handle::Rotate(1),
            pivot,
            axis: Vec3::Y,
            parent_axis: Vec3::Y,
            start_translate: [0.0; 3],
            start_rotate: [0.0; 3],
            start_size: [1.0, 1.0],
            start_card_depth: 1.0,
            start_scale: [1.0; 3],
            start_uniform_scale: 1.0,
            target: GizmoTarget::Card,
            last_angle: before,
            accum_degrees: 0.0,
            start_radius: 40.0,
            accum: 0.0,
        });
        let after = (-179.0_f32).to_radians();
        let pointer = Pos2::new(
            origin.x + after.cos() * 40.0,
            origin.y + after.sin() * 40.0,
        );
        apply_drag(&mut state, &mut g, &view, r, pointer, egui::Vec2::ZERO);
        let rot = g.node(card).unwrap().f("rotate_y");
        assert!((rot - 2.0).abs() < 0.1, "a 2 degree seam crossing should not wrap: {rot}");
    }

    #[test]
    fn gizmo_drag_honours_auto_key_like_a_2d_control() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let plan = compile(&g, Some(card), None);
        let (mut state, view, r) = rig();
        let c = &plan.cards[0];
        let pivot = card_pivot(c);
        let arm = arm_length(&view, r, pivot);
        let tip = view.screen(pivot + card_axis(c, 0) * arm, r).unwrap();

        state.drag = Some(begin_drag(&g, &view, r, c, Handle::Translate(0), tip));
        let moved = tip + egui::Vec2::new(40.0, 0.0);
        assert!(apply_drag_frame_keyed(
            &mut state,
            &mut g,
            &view,
            r,
            moved,
            egui::Vec2::new(40.0, 0.0),
            12,
            true,
            false,
        ));
        let p = g.node(card).unwrap().param("translate_x").unwrap();
        assert!(p.is_animated(), "AutoKey should start a 3D animation on drag");
        assert!(p.key_at(12.0).is_some(), "the key must land on the playhead");
    }

    #[test]
    fn dragging_the_y_arrow_moves_the_card_up() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let plan = compile(&g, Some(card), None);
        let (mut state, view, r) = rig();
        let c = &plan.cards[0];
        let pivot = card_pivot(c);
        let arm = arm_length(&view, r, pivot);
        let tip = view.screen(pivot + card_axis(c, 1) * arm, r).unwrap();

        state.drag = Some(begin_drag(&g, &view, r, c, Handle::Translate(1), tip));
        // Screen -Y is world +Y.
        apply_drag(&mut state, &mut g, &view, r, tip, egui::Vec2::new(0.0, -30.0));
        let y = g.node(card).unwrap().f("translate_y");
        assert!(y > 0.0, "dragging up should move +Y, got {y}");
    }

    #[test]
    fn a_quarter_turn_of_the_ring_rotates_ninety_degrees() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let plan = compile(&g, Some(card), None);
        let (mut state, view, r) = rig();
        let c = &plan.cards[0];
        let pivot = card_pivot(c);
        let origin = view.screen(pivot, r).unwrap();

        // Start pointing right of the pivot, then drag to directly below it.
        state.drag = Some(GizmoDrag {
            node: card,
            handle: Handle::Rotate(1),
            pivot,
            axis: Vec3::Y,
            parent_axis: Vec3::Y,
            start_translate: [0.0; 3],
            start_rotate: [0.0; 3],
            start_size: [1.0, 1.0],
            start_card_depth: 1.0,
            start_scale: [1.0; 3],
            start_uniform_scale: 1.0,
            target: GizmoTarget::Card,
            last_angle: 0.0,
            accum_degrees: 0.0,
            start_radius: 40.0,
            accum: 0.0,
        });
        let below = Pos2::new(origin.x, origin.y + 40.0);
        apply_drag(&mut state, &mut g, &view, r, below, egui::Vec2::ZERO);
        let rot = g.node(card).unwrap().f("rotate_y");
        assert!((rot - 90.0).abs() < 1e-3, "expected 90 degrees, got {rot}");
        // Nothing else moved.
        assert_eq!(g.node(card).unwrap().f("translate_x"), 0.0);
    }

    #[test]
    fn scaling_outwards_doubles_the_card() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        g.node_mut(card).unwrap().set_f("width", 2.0);
        g.node_mut(card).unwrap().set_f("height", 3.0);
        let plan = compile(&g, Some(card), None);
        let (mut state, view, r) = rig();
        let c = &plan.cards[0];
        let origin = view.screen(card_pivot(c), r).unwrap();

        state.drag = Some(GizmoDrag {
            node: card,
            handle: Handle::Scale,
            pivot: card_pivot(c),
            axis: Vec3::ZERO,
            parent_axis: Vec3::ZERO,
            start_translate: [0.0; 3],
            start_rotate: [0.0; 3],
            start_size: [2.0, 3.0],
            start_card_depth: 1.0,
            start_scale: [1.0; 3],
            start_uniform_scale: 1.0,
            target: GizmoTarget::Card,
            last_angle: 0.0,
            accum_degrees: 0.0,
            start_radius: 20.0,
            accum: 0.0,
        });
        let twice = Pos2::new(origin.x + 40.0, origin.y);
        apply_drag(&mut state, &mut g, &view, r, twice, egui::Vec2::ZERO);
        assert!((g.node(card).unwrap().f("width") - 4.0).abs() < 1e-3);
        assert!((g.node(card).unwrap().f("height") - 6.0).abs() < 1e-3);
    }

    /// A card inside a rotated Axis must show its gizmo along the Axis's axes,
    /// not the world's, because that is the space its knobs act in.
    #[test]
    fn gizmo_axes_follow_the_parent_transform() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let axis = g.add_node(NodeKind::Transform3D, [0.0, 100.0]);
        g.node_mut(axis).unwrap().set_f("rotate_z", 90.0);
        g.connect(card, axis, 0).unwrap();
        let plan = compile(&g, Some(axis), None);
        let c = &plan.cards[0];
        let x = card_axis(c, 0);
        assert!(x.x.abs() < 1e-4 && (x.y - 1.0).abs() < 1e-4, "parent +X should be +Y: {x:?}");
    }

    #[test]
    fn gizmo_can_use_scene_global_or_object_local_axes() {
        let mut g = Graph::new();
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let axis = g.add_node(NodeKind::Transform3D, [0.0, 100.0]);
        g.node_mut(axis).unwrap().set_f("rotate_z", 90.0);
        g.connect(card, axis, 0).unwrap();
        let plan = compile(&g, Some(axis), None);
        let frame = GizmoFrame::from_card(&plan.cards[0], &g);

        let global = frame.axis(0, TransformSpace::Global);
        let local = frame.axis(0, TransformSpace::Local);
        assert!(close(global.x, 1.0, 1e-5), "global X should be scene X: {global:?}");
        assert!((global - local).length() > 0.5, "local axes should follow the object");

        let (_, view, r) = rig();
        let drag = begin_drag_frame(
            &g,
            &view,
            r,
            &frame,
            Handle::Translate(0),
            Pos2::ZERO,
            TransformSpace::Global,
        );
        assert!(close(drag.axis.x, 1.0, 1e-5));
        let back = frame.parent.transform_vector(drag.parent_axis).normalized();
        assert!(close(back.x, 1.0, 1e-5), "parent axis must convert back to global X: {back:?}");
    }

    #[test]
    fn gizmo_space_defaults_to_local() {
        assert_eq!(Viewport3D::default().transform_space, TransformSpace::Local);
    }

    #[test]
    fn card_textures_are_visible_without_enabling_global_fill() {
        let mut state = Viewport3D::default();
        assert!(!state.show_filled);
        assert!(card_fill_visible(&state), "cards should be textured by default");
        assert!(state.show_projection, "projection preview is on by default");
        state.show_card_textures = false;
        assert!(!card_fill_visible(&state));
        state.show_filled = true;
        assert!(card_fill_visible(&state), "Fill still shows every object");
        state.show_projection = false;
        assert!(!state.show_projection);
    }

    #[test]
    fn viewport_lighting_is_enabled_by_default_and_uses_light_colour() {
        assert!(Viewport3D::default().show_lighting);
        let light = CompiledLight {
            node: 1,
            name: "Key".into(),
            kind: LightKind::Direct,
            colour: [1.0, 0.2, 0.2],
            intensity: 2.0,
            range: 10.0,
            world: Mat4::IDENTITY,
            area_width: 1.0,
            area_height: 1.0,
            area_samples: 1,
            spot_angle: 30.0,
            spot_penumbra: 0.0,
            hdri_path: String::new(),
            hdri_rotation: 0.0,
            hdri_samples: 32,
            hdri_specular: 1.0,
            hdri_ao_strength: 0.5,
            hdri_ao_samples: 8,
            hdri_ao_radius: 5.0,
            hdri_map: None,
            cast_shadow: false,
            shadow_softness: 0.0,
            shadow_bias: 0.0,
            self_shadow: true,
            link_mode: crate::engine::scene::LightLinkMode::All,
            link_targets: Vec::new(),
        };
        // An identity direct light points along +Z; face the test surface
        // towards it so the light's red colour has a non-zero contribution.
        let lit = viewport_light_rgb(std::slice::from_ref(&light), Vec3::ZERO, Vec3::Z, true);
        assert!(lit[0] > lit[1], "a red direct light must tint the preview");
        assert_eq!(
            viewport_light_rgb(std::slice::from_ref(&light), Vec3::ZERO, Vec3::Z, false),
            [1.0, 1.0, 1.0]
        );
    }

    #[test]
    fn projector_plate_uv_matches_the_rasteriser_mapping() {
        let camera = Camera {
            translate: Vec3::new(0.0, 0.0, 10.0),
            projection: Projection::Orthographic,
            ortho_height: 10.0,
            ..Camera::default()
        };
        // A 10-unit square frame maps (-5,-5) to (0,0) from the bottom-left,
        // which is (0,1) in egui's top-left texture space.
        let view_proj = camera.view_projection(1.0);
        let uv = projector_plate_uv(&view_proj, Vec3::new(-2.5, -2.5, 0.0), false).unwrap();
        assert!(close(uv.x, 0.25, 1e-5), "uv.x was {}", uv.x);
        assert!(close(uv.y, 0.75, 1e-5), "uv.y was {}", uv.y);

        // Points outside the projector frame and behind a perspective lens
        // have no plate to sample.
        assert!(projector_plate_uv(&view_proj, Vec3::new(-6.0, 0.0, 0.0), false).is_none());
        let behind = Camera::default();
        let behind_vp = behind.view_projection(1.0);
        assert!(projector_plate_uv(&behind_vp, Vec3::new(0.0, 0.0, 5.0), true).is_none());
    }

    #[test]
    fn axes_are_the_exact_red_green_blue_primaries() {
        assert_eq!(axis_colour(0), Color32::RED);
        assert_eq!(axis_colour(1), Color32::GREEN);
        assert_eq!(axis_colour(2), Color32::BLUE);
        assert_eq!(handle_colour(0), Color32::RED);
        assert_eq!(handle_colour(1), Color32::GREEN);
        assert_eq!(handle_colour(2), Color32::BLUE);
    }

    #[test]
    fn transform3d_gizmo_moves_rotates_and_scales() {
        let mut g = Graph::new();
        let axis_node = g.add_node(NodeKind::Transform3D, [0.0, 0.0]);
        let card = g.add_node(NodeKind::Card3D, [0.0, 100.0]);
        g.connect(card, axis_node, 0).unwrap();
        let plan = compile(&g, Some(axis_node), None);
        let frame = GizmoFrame::from_transform(&plan.transforms[0]);
        let (mut state, view, r) = rig();
        let pivot = frame.pivot;
        let origin = view.screen(pivot, r).unwrap();
        let arm = arm_length(&view, r, pivot);

        // The X arrow translates the rig in its parent's X.
        let tip = view.screen(pivot + frame.axis(0, TransformSpace::Local) * arm, r).unwrap();
        assert_eq!(hit_gizmo_frame(&view, r, &frame, tip, TransformSpace::Local), Some(Handle::Translate(0)));
        state.drag = Some(begin_drag_frame(&g, &view, r, &frame, Handle::Translate(0), tip, TransformSpace::Local));
        let changed = apply_drag_frame(
            &mut state,
            &mut g,
            &view,
            r,
            tip,
            egui::Vec2::new(30.0, 0.0),
        );
        assert!(changed);
        assert!(g.node(axis_node).unwrap().f("translate_x") > 0.0);

        // The Y ring rotates it, exactly as the card gizmo does.
        state.drag = None;
        state.drag = Some(begin_drag_frame(&g, &view, r, &frame, Handle::Rotate(1), origin, TransformSpace::Local));
        apply_drag_frame(
            &mut state,
            &mut g,
            &view,
            r,
            Pos2::new(origin.x, origin.y + 40.0),
            egui::Vec2::ZERO,
        );
        let rot = g.node(axis_node).unwrap().f("rotate_y");
        assert!((rot - 90.0).abs() < 1e-3, "expected 90 degrees, got {rot}");
        assert_eq!(g.node(axis_node).unwrap().f("translate_x") > 0.0, true);

        // Per-axis scale boxes live on the arrows and write only that axis.
        state.drag = None;
        let box_at = view.screen(pivot + frame.axis(0, TransformSpace::Local) * arm * 0.55, r).unwrap();
        assert_eq!(hit_gizmo_frame(&view, r, &frame, box_at, TransformSpace::Local), Some(Handle::ScaleAxis(0)));
        let start = Pos2::new(origin.x + 20.0, origin.y);
        let end = Pos2::new(origin.x + 40.0, origin.y);
        state.drag = Some(begin_drag_frame(&g, &view, r, &frame, Handle::ScaleAxis(0), start, TransformSpace::Local));
        apply_drag_frame(&mut state, &mut g, &view, r, end, egui::Vec2::new(20.0, 0.0));
        let n = g.node(axis_node).unwrap();
        assert!((n.f("scale_x") - 2.0).abs() < 1e-4, "scale_x: {}", n.f("scale_x"));
        assert!((n.f("scale_y") - 1.0).abs() < 1e-4);
        assert!((n.f("scale_z") - 1.0).abs() < 1e-4);
    }

    #[test]
    fn textures_are_downsampled_to_the_cap() {
        let img = Image::filled(2048, 1024, [1.0; 4]);
        let small = downscale(&img, 512);
        assert_eq!((small.w, small.h), (512, 256));
        // An image that already fits is left alone.
        let tiny = Image::filled(64, 64, [1.0; 4]);
        assert_eq!(downscale(&tiny, 512).w, 64);
    }

    #[test]
    fn pane_layout_follows_the_maya_reference() {
        assert_eq!(ViewLayout::Single.count(), 1);
        assert_eq!(ViewLayout::Two.count(), 2);
        assert_eq!(ViewLayout::Four.count(), 4);
        let four: Vec<_> = (0..4)
            .map(|pane| ViewLayout::Four.preset_for_pane(pane).label())
            .collect();
        assert_eq!(four, vec!["top -Y", "persp", "front -Z", "side -X"]);
        let two: Vec<_> = (0..2)
            .map(|pane| ViewLayout::Two.preset_for_pane(pane).label())
            .collect();
        assert_eq!(two, vec!["top -Y", "persp"]);
        assert_eq!(ViewLayout::Single.preset_for_pane(0).label(), "persp");
        let labels: Vec<_> = VIEW_PRESETS.iter().map(|preset| preset.label()).collect();
        assert_eq!(labels, vec!["persp", "top -Y", "front -Z", "side -X", "cam"]);
    }

    #[test]
    fn orthographic_presets_share_the_pivot_and_keep_their_axes() {
        let state = Viewport3D {
            distance: 10.0,
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            ..Viewport3D::default()
        };
        let plan = ScenePlan::default();
        let persp = state.preset_view(&plan, ViewPreset::Persp, 4.0 / 3.0);
        assert!(persp.ortho.is_none());
        for preset in [ViewPreset::Top, ViewPreset::Front, ViewPreset::Side] {
            let view = state.preset_view(&plan, preset, 4.0 / 3.0);
            assert!(view.ortho.is_some(), "{preset:?} must be orthographic");
            assert!((view.eye - state.target).length() > 9.9);
        }
        let top = state.preset_view(&plan, ViewPreset::Top, 4.0 / 3.0);
        let front = state.preset_view(&plan, ViewPreset::Front, 4.0 / 3.0);
        let side = state.preset_view(&plan, ViewPreset::Side, 4.0 / 3.0);
        assert!(top.eye.y > state.target.y);
        assert!(front.eye.z > state.target.z);
        assert!(side.eye.x > state.target.x);
    }

    #[test]
    fn models_and_transforms_are_selectable_in_the_scene_view() {
        let mut g = Graph::new();
        let model = g.add_node_named(NodeKind::Model3D, "Cube", [0.0, 0.0]);
        if let Some(n) = g.node_mut(model) {
            let path = n.params.iter_mut().find(|p| p.key == "model_path").unwrap();
            path.value = Value::Text("Comps/SampleCube.glb".into());
        }
        let plan = compile(&g, Some(model), None);
        let state = Viewport3D {
            distance: 10.0,
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            ..Viewport3D::default()
        };
        let view = state.orbit_view(4.0 / 3.0);
        let r = rect();
        let centre = view.screen(Vec3::ZERO, r).unwrap();
        assert_eq!(
            pick_model(&plan, &view, r, centre, &HashMap::new(), 0, 24.0),
            Some(model)
        );

        let mut g2 = Graph::new();
        let axis = g2.add_node_named(NodeKind::Transform3D, "Axis", [0.0, 0.0]);
        if let Some(n) = g2.node_mut(axis) {
            let p = n.params.iter_mut().find(|p| p.key == "translate_x").unwrap();
            p.value = Value::Float(3.0);
        }
        let plan2 = compile(&g2, Some(axis), None);
        let marker = view.screen(Vec3::new(3.0, 0.0, 0.0), r).unwrap();
        assert_eq!(pick_transform(&plan2, &view, r, marker), Some(axis));
    }

    #[test]
    fn solve_point_overlay_frames_the_triangulated_cloud() {
        let mut state = Viewport3D::default();
        assert!(!state.show_solve_points);
        state.set_solve_points(vec![
            SolvePointMarker {
                world: Vec3::new(10.0, 0.0, 0.0),
                track: 0,
                node: Some(3),
                point: Some(0),
            },
            SolvePointMarker {
                world: Vec3::new(14.0, 0.0, 0.0),
                track: 1,
                node: Some(3),
                point: Some(1),
            },
        ]);
        assert!(state.show_solve_points);
        state.frame_solve_points();
        assert!((state.target - Vec3::new(12.0, 0.0, 0.0)).length() < 1e-5);
        assert!(state.distance >= 2.5 && state.distance < 1.0e6);

        state.set_solve_points(Vec::new());
        assert!(!state.show_solve_points);
    }
    #[test]
    fn camera_img_plate_wins_over_the_parameters_still() {
        let mut g = Graph::new();
        let camera = g.add_node_named(NodeKind::Camera3D, "Cam", [0.0, 0.0]);
        let plate = g.add_node_named(NodeKind::Background, "Plate", [-200.0, 0.0]);
        let node = g.node(camera).unwrap();
        assert_eq!(camera_plate_source(node), None);
        assert_eq!(node.t("bg_path"), "");
        assert_eq!(node.b("bg_enabled"), false);

        g.connect(plate, camera, 0).unwrap();
        let node = g.node(camera).unwrap();
        assert_eq!(camera_plate_source(node), Some(plate));
        // The stored file path is left untouched: disconnecting restores it.
        assert_eq!(node.t("bg_path"), "");
    }

    #[test]
    fn camera_backdrop_fills_the_lens_frame_exactly() {
        let cam = Camera::default();
        let aspect = 16.0 / 9.0;
        let view = view_from_camera(&cam, aspect);
        let world = cam.world();
        let corners = backdrop_corners(&cam, aspect, 10.0);
        let projected: Vec<[f32; 2]> = corners
            .iter()
            .map(|p| view.project(world.transform_point(*p)).unwrap())
            .collect();
        assert!((projected[0][0] + 1.0).abs() < 1e-3);
        assert!((projected[0][1] + 1.0).abs() < 1e-3);
        assert!((projected[2][0] - 1.0).abs() < 1e-3);
        assert!((projected[2][1] - 1.0).abs() < 1e-3);
    }

}
