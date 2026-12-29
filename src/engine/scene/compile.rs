//! Compiles the graph's 3D subgraph into a flat list of cards and cameras.
//!
//! The walk starts at a `ScanlineRender`'s Scene socket and goes upstream. It
//! carries a transform stack, so a `Transform3D` applies to everything below it
//! — the same contract as an Axis in Nuke — and emits a card instance for every
//! `Card3D` it reaches, with the accumulated parent transform already folded in.
//!
//! Deliberately, the walk does not stop at 3D nodes. Any operator can sit
//! between a card and the render — a Null, a Merge of two card branches, a
//! Custools wrapper — and the cards behind it are still part of the scene. That
//! is what makes a 3D branch feel like part of the comp rather than a foreign
//! island in it.
//!
//! A `Scene3D` hub is the explicit way to gather those branches. It has a
//! variable number of Object sockets, each of which may hold a plane object
//! (`Card3D`), a `Transform3D` subtree, a camera, or another `Scene3D`. This is
//! the same shape as Fusion's 3D merge: the renderer reads one scene and one
//! camera, and the hub says which elements belong to the shot.
//!
//! Two guards keep a broken graph from hanging the renderer: a visited set, so a
//! cycle is reported instead of followed, and a depth cap, so a pathological
//! graph terminates.
//!
//! The compiler produces a *description* only. It never rasterises and never
//! touches pixels, so it is testable against a graph built by hand, and the
//! renderer is free to resolve textures through its own cache.

use std::collections::HashSet;
use std::sync::Arc;

use super::bend::{Bend, BendAxis};
use super::camera::{Camera, Projection};
use super::hdri::HdriMap;
use super::import::load_model;
use super::model::Model;
use super::icons::{IconKind, LIGHT_TYPE_OPTIONS};
use super::material::{Displacement, DisplacementDirection, PbrMaterial};
use super::mesh::Mesh;
use super::particle_system::EmitterConfig;
use super::primitives::Primitive;
use super::text_mesh::{self, TextMeshStyle};
use super::math::{Mat4, Vec3};
use crate::engine::Image;
use crate::model::{
    Graph, Node, NodeId, NodeKind, MATERIAL_COLOR_SLOT, MATERIAL_CUTOFF_SLOT,
    MATERIAL_HEIGHT_SLOT, MATERIAL_METAL_SLOT, MATERIAL_ROUGH_SLOT, MODEL_MATERIAL_SLOT,
    SCENE_CAM_SLOT, TEXT_BEVEL_RESOLUTION_KEY, TEXT_GEOMETRY_LEGACY, TEXT_MATERIAL_SLOT,
    TEXT_SHADING_KEY, TEXT_SHADING_LIT,
};

/// How deep the walk will follow upstream connections before giving up. Real
/// comps nest a few dozen levels at most; this only exists to bound the work.
const MAX_DEPTH: usize = 512;

/// Raster settings for a `Text3D` object. Blender's text is a curve; Noda
/// rasterises the same editable body with the bundled font and places the
/// resulting premultiplied image on a plane. Keeping the style in the compiled
/// plan lets the renderer and the viewport generate the identical plate.
#[derive(Clone, Debug)]
pub struct TextStyle {
    pub body: String,
    pub font: String,
    pub px: f32,
    pub spacing: f32,
    pub shear: f32,
    pub line_spacing: f32,
    pub colour: [f32; 4],
    pub align: usize,
    pub anchor_x: f32,
    pub baseline: f32,
    pub bold: bool,
    pub underline: bool,
    pub texture_w: usize,
    pub texture_h: usize,
}

/// Generate the premultiplied text plate for a compiled 3D Text object.
pub fn text_image(style: &TextStyle) -> Image {
    crate::engine::text::render(
        style.texture_w,
        style.texture_h,
        &style.body,
        0,
        &style.font,
        style.px,
        style.spacing,
        style.shear,
        1.0,
        style.colour,
        [
            style.anchor_x / style.texture_w.max(1) as f32,
            style.baseline / style.texture_h.max(1) as f32,
        ],
        0,
        24.0,
        0,
        0,
        style.align,
        style.bold,
        style.underline,
        style.line_spacing,
    )
}

/// One plane object (`Card3D` or `Text3D`) found in the subgraph, with its
/// world transform resolved.
#[derive(Clone, Debug)]
pub struct CompiledCard {
    /// The `Card3D` node this came from, for error messages and viewport picking.
    pub node: NodeId,
    /// Node name at compile time, so a warning can name the card.
    pub name: String,
    /// Card-space to world transform, including every `Transform3D` above it.
    pub world: Mat4,
    /// The accumulated parent transform on its own, without the card's own
    /// placement. The viewport needs it to draw gizmo axes in the space the
    /// card's translate/rotate knobs actually act in.
    pub parent: Mat4,
    /// Node feeding the card's texture, if any. `None` on a `Text3D`, whose
    /// plate is generated from `text` instead.
    pub texture_source: Option<NodeId>,
    /// Set on `Text3D` cards so both render paths draw the same glyphs.
    pub text: Option<TextStyle>,
    /// Per-channel tint, used to darken the layers of extruded text.
    pub tint: [f32; 3],
    pub opacity: f32,
    pub double_sided: bool,
    /// Wireframe density of the plane. Defaults to 10×10 and is the control
    /// mesh that Bend deforms.
    pub subdiv_x: usize,
    pub subdiv_y: usize,
    /// Signed Bend applied to that control mesh. `Bend::OFF` on flat cards.
    pub bend: Bend,
}

/// One `Camera3D` found in the subgraph.
#[derive(Clone, Debug)]
pub struct CompiledCamera {
    pub node: NodeId,
    pub name: String,
    pub camera: Camera,
}

/// A camera-like object that carries a plate through the same 3D Scene hub.
/// It is not drawn as geometry: the renderer uses its lens to project the
/// plate onto every object in the compiled scene.
#[derive(Clone, Debug)]
pub struct CompiledProjector {
    pub node: NodeId,
    pub name: String,
    /// The Enabled knob. Disabled projectors still compile so the viewport can
    /// place their icon, but they never affect the render.
    pub enabled: bool,
    /// Lens and accumulated parent transform, including any `Transform3D` rig.
    pub camera: Camera,
    /// Node feeding the IMG socket. The renderer resolves it at render time.
    pub texture_source: Option<NodeId>,
    /// How strongly the projected plate covers each object's own surface.
    pub opacity: f32,
}

/// A light's behavior, selected by the `Light3D` type parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightKind {
    Point,
    Direct,
    Ambient,
    Planar,
    Spot,
    Hdri,
}

impl LightKind {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => LightKind::Direct,
            2 => LightKind::Ambient,
            3 => LightKind::Planar,
            4 => LightKind::Spot,
            5 => LightKind::Hdri,
            _ => LightKind::Point,
        }
    }

    pub fn icon(self) -> IconKind {
        match self {
            LightKind::Point => IconKind::PointLight,
            LightKind::Direct => IconKind::DirectLight,
            LightKind::Ambient => IconKind::AmbientLight,
            LightKind::Planar => IconKind::PlanarLight,
            LightKind::Spot => IconKind::SpotLight,
            // No dedicated mesh yet; an HDRI is still an environment fill.
            LightKind::Hdri => IconKind::AmbientLight,
        }
    }

    pub fn name(self) -> &'static str {
        LIGHT_TYPE_OPTIONS[self as usize]
    }
}

/// Outer and inner cone cosines for a Spot light. `spot_angle` is the outer
/// half-angle in degrees; `spot_penumbra` is the fraction of that angle used
/// for the soft edge. Both renderers call this so their cones agree.
pub fn spot_cosines(angle_deg: f32, penumbra: f32) -> (f32, f32) {
    let outer_angle = angle_deg.clamp(1.0, 89.0);
    let outer = outer_angle.to_radians().cos();
    let blend = penumbra.clamp(0.0, 0.95);
    let inner_angle = (outer_angle * (1.0 - blend)).max(0.1);
    let inner = inner_angle.to_radians().cos();
    (outer, if inner <= outer { (outer + 1.0e-4).min(1.0) } else { inner })
}

/// Smooth cone weight, 0 outside the outer cone and 1 inside the inner cone.
pub fn spot_weight(cos_theta: f32, cos_outer: f32, cos_inner: f32) -> f32 {
    if cos_inner <= cos_outer {
        return if cos_theta >= cos_outer { 1.0 } else { 0.0 };
    }
    let t = ((cos_theta - cos_outer) / (cos_inner - cos_outer)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Which objects a light is allowed to affect. `All` keeps the historical
/// behaviour; `Include` and `Exclude` match a `Model3D` by node id or name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightLinkMode {
    All,
    Include,
    Exclude,
}

impl LightLinkMode {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => LightLinkMode::Include,
            2 => LightLinkMode::Exclude,
            _ => LightLinkMode::All,
        }
    }
}

/// One `Light3D` found in the subgraph. Lights do not draw pixels themselves;
/// they are carried in the plan so the viewport can show their icons and the
/// rasteriser can shade geometry from them.
#[derive(Clone, Debug)]
pub struct CompiledLight {
    pub node: NodeId,
    pub name: String,
    pub kind: LightKind,
    /// Linear RGB light colour, from the node's colour parameter.
    pub colour: [f32; 3],
    pub intensity: f32,
    /// Falloff distance for point lights, in world units.
    pub range: f32,
    /// Light-space to world transform, including every parent transform.
    pub world: Mat4,
    /// Rectangular emitter size, used by the `Area` light type.
    pub area_width: f32,
    pub area_height: f32,
    pub area_samples: usize,
    /// Outer cone half-angle in degrees and soft-edge fraction for `Spot`.
    pub spot_angle: f32,
    pub spot_penumbra: f32,
    /// Equirectangular EXR used by the `HDRI` environment light.
    pub hdri_path: String,
    /// Panorama rotation in degrees, applied before hemisphere integration.
    pub hdri_rotation: f32,
    /// Deterministic cosine-hemisphere sample count for diffuse irradiance.
    pub hdri_samples: usize,
    /// Strength of the roughness-filtered environment reflection.
    pub hdri_specular: f32,
    /// How strongly scene geometry darkens environment diffuse and specular.
    pub hdri_ao_strength: f32,
    /// Deterministic occlusion rays per pixel, using `shadow_bias` as offset.
    pub hdri_ao_samples: usize,
    /// Maximum world-space reach of an occlusion ray.
    pub hdri_ao_radius: f32,
    /// Decoded float map. `None` means the path is missing or failed to load.
    pub hdri_map: Option<Arc<HdriMap>>,
    /// Deterministic ray shadows, off by default so existing comps are unchanged.
    pub cast_shadow: bool,
    /// Let a mesh block rays cast from its own surface, producing creases and
    /// contact darkening on the object itself as well as on its neighbours.
    pub self_shadow: bool,
    pub shadow_softness: f32,
    pub shadow_bias: f32,
    /// Object inclusion/exclusion for this light.
    pub link_mode: LightLinkMode,
    pub link_targets: Vec<String>,
}

/// Image sockets of a 3D Material. The compiler only records which node feeds
/// each channel; resolving them needs the graph and the current frame, which
/// only the renderer has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MaterialSources {
    pub height: Option<NodeId>,
    pub color: Option<NodeId>,
    pub metal: Option<NodeId>,
    pub rough: Option<NodeId>,
    pub cutoff: Option<NodeId>,
}

impl MaterialSources {
    /// Every wired socket, in slot order, so the viewport and renderer can
    /// preload exactly what the material needs.
    pub fn all(&self) -> impl Iterator<Item = NodeId> + '_ {
        [
            self.height,
            self.color,
            self.metal,
            self.rough,
            self.cutoff,
        ]
        .into_iter()
        .flatten()
    }

    /// Read the five sockets off a 3D Material node.
    pub fn from_material(node: &Node) -> Self {
        let slot = |i: usize| node.inputs.get(i).copied().flatten();
        MaterialSources {
            height: slot(MATERIAL_HEIGHT_SLOT),
            color: slot(MATERIAL_COLOR_SLOT),
            metal: slot(MATERIAL_METAL_SLOT),
            rough: slot(MATERIAL_ROUGH_SLOT),
            cutoff: slot(MATERIAL_CUTOFF_SLOT),
        }
    }
}

/// An imported model found in the subgraph, with its world transform resolved.
#[derive(Clone, Debug)]
pub struct CompiledModel {
    pub node: NodeId,
    pub name: String,
    pub model: Arc<Model>,
    pub world: Mat4,
    /// PBR override wired into 3D Model's Material socket. `None` keeps the
    /// material embedded in the imported file.
    pub material: Option<PbrMaterial>,
    /// Images feeding that material's channels. Kept as node ids because only
    /// the renderer has the graph and frame needed to resolve them.
    pub sources: MaterialSources,
}

/// A `Text3D` compiled into a real triangle mesh. The mesh is generated once
/// per style and shared through an `Arc`, so an animated transform does not
/// rebuild glyph geometry every frame.
#[derive(Clone, Debug)]
pub struct CompiledText {
    pub node: NodeId,
    pub name: String,
    pub mesh: Arc<Mesh>,
    pub world: Mat4,
    pub parent: Mat4,
    pub material: PbrMaterial,
    /// Image channels wired into the 3D Material on the node's Material socket.
    /// Empty when nothing is wired: the text then uses its flat colour.
    pub sources: MaterialSources,
    /// `Shading = Lit`, or a Material wired into the socket. Unlit text emits
    /// its authored colour directly, so the viewport must not apply scene
    /// lights to it either.
    pub lit: bool,
}

/// A `Transform3D` found in the scene, with its resolved world and parent
/// matrices. The viewport uses these to draw and drag its gizmo.
#[derive(Clone, Debug)]
pub struct CompiledTransform {
    pub node: NodeId,
    pub name: String,
    pub world: Mat4,
    pub parent: Mat4,
}

/// A deterministic particle emitter found in the subgraph. Simulation happens
/// at render time because it needs the frame and project FPS.
#[derive(Clone, Debug)]
pub struct CompiledEmitter {
    pub node: NodeId,
    pub name: String,
    pub config: EmitterConfig,
    /// Node scale multiplies each billboard's size without moving its origin.
    pub scale: f32,
    /// True: quads turn towards the active camera. False: they stay in the
    /// emitter's parent XY plane, useful for flat sheets of sprites.
    pub face_camera: bool,
    /// `Add` emits light, `Over` treats sprites as opaque smoke/flags. Add is
    /// the default because translucent sprite edges must not darken brighter
    /// particles underneath when Motion Blur stretches them.
    pub blend_additive: bool,
    /// Simulation frame evaluated when the comp sits at frame 0. Lets a shot
    /// start from an already established particle state without pre-rolling
    /// the timeline.
    pub simulation_start: i32,
    /// Shutter fraction used to stretch each sprite along its velocity.
    pub motion_blur: f32,
    /// Optional IMG plate supplying particle colour and alpha.
    pub texture_source: Option<NodeId>,
    /// Parent transform above the emitter, applied to every particle position.
    pub parent: Mat4,
}

impl CompiledVolume {
    pub fn placement_transform(&self, source: &super::volume::VolumeTransform, min: [i32; 3], max: [i32; 3]) -> Mat4 {
        match self.placement {
            1 => self.parent,
            2 => super::volume::parent_about_center(&self.parent, self.scale, self.reference_pivot),
            _ => super::volume::parent_about_center(&self.parent, self.scale, super::volume::grid_center(source, min, max)),
        }
    }
}

/// A sparse volume discovered in the subgraph. The file is resolved at render
/// time because the frame number is not known while compiling.
#[derive(Clone, Debug)]
pub struct CompiledVolume {
    pub node: NodeId,
    pub name: String,
    /// Raw path template; `#` and `%04d` placeholders are expanded per frame.
    pub path: String,
    pub sequence: bool,
    pub seq_first: i32,
    pub seq_last: i32,
    pub seq_step: i32,
    pub seq_start: i32,
    /// Comma-separated grid names, or `*` for every scalar grid.
    pub grids: String,
    pub density_grid: String,
    pub emission_grid: String,
    /// 0 = Heat, 1 = Blackbody, 2 = RGB grids.
    pub emission_mode: usize,
    pub emission_gain: f32,
    pub fire_intensity: f32,
    pub smoke: [f32; 3],
    pub fire: [f32; 3],
    pub temperature_grid: String,
    pub temperature_scale: f32,
    pub rgb_grids: [String; 3],
    pub density_threshold: f32,
    pub density_gamma: f32,
    pub density_scale: f32,
    pub density_mode: super::volume::DensityNormalization,
    pub quality: super::volume::VolumeQuality,
    /// 0 = Off, 1 = Smoke, 2 = Fire, 3 = Alpha.
    pub solo: usize,
    /// Scene light and HDRI response applied to the smoke term.
    pub lighting: f32,
    /// Strength of density self-shadowing along light rays.
    pub self_shadow: f32,
    /// Henyey-Greenstein anisotropy and multiple-scattering weight.
    pub anisotropy: f32,
    pub multi_scatter: f32,
    /// Vector grid used for velocity streaks; empty auto-selects one.
    pub vector_grid: String,
    /// Shutter length for advecting density along the vector grid.
    pub velocity_streaks: f32,
    pub steps: usize,
    pub coordinate_system: usize,
    pub cache_frames: usize,
    pub scale: f32,
    /// 0: legacy per-frame centre; 1: source origin; 2: saved fit reference.
    pub placement: usize,
    pub reference_pivot: Vec3,
    /// Parent transform above the volume, applied when sampling in world space.
    pub parent: Mat4,
}

/// The compiled scene: what to draw and through which lens.
#[derive(Clone, Debug, Default)]
pub struct ScenePlan {
    pub cards: Vec<CompiledCard>,
    pub cameras: Vec<CompiledCamera>,
    pub projectors: Vec<CompiledProjector>,
    pub lights: Vec<CompiledLight>,
    pub models: Vec<CompiledModel>,
    pub texts: Vec<CompiledText>,
    pub emitters: Vec<CompiledEmitter>,
    pub volumes: Vec<CompiledVolume>,
    pub transforms: Vec<CompiledTransform>,
    /// Problems worth surfacing in the renderer log: cycles, a missing camera,
    /// a degenerate transform.
    pub warnings: Vec<String>,
}

impl ScenePlan {
    /// The camera to render through, or `None` when the scene has none.
    ///
    /// A camera connected to a 3D Scene hub's CAM socket wins; otherwise the
    /// first camera found in the scene is used, which is what makes dropping a
    /// camera anywhere in a 3D branch work without extra wiring.
    pub fn active_camera(&self, preferred: Option<NodeId>) -> Option<&CompiledCamera> {
        if let Some(id) = preferred {
            if let Some(cam) = self.cameras.iter().find(|c| c.node == id) {
                return Some(cam);
            }
        }
        self.cameras.first()
    }

    /// The projector whose plate will be used. The first cut supports one
    /// active projector per scene; later ones are still compiled so the
    /// viewport can show their icons, but only this one affects the render.
    pub fn active_projector(&self) -> Option<&CompiledProjector> {
        self.projectors.iter().find(|p| p.enabled)
    }
}

/// Read a `translate_x` / `translate_y` / `translate_z` triple.
fn vec3_param(n: &Node, prefix: &str) -> Vec3 {
    Vec3::new(
        n.f(&format!("{prefix}_x")),
        n.f(&format!("{prefix}_y")),
        n.f(&format!("{prefix}_z")),
    )
}

/// The world transform a `Card3D` describes: translate, rotate, then size the
/// unit quad to `width` × `height`. A card is flat, so `Z` scale stays at 1.
pub fn card_world(n: &Node) -> Mat4 {
    card_world_with_aspect(n, None)
}

/// Same as [`card_world`], but optionally snaps the card to the project's
/// aspect ratio. Height remains the controlling size; width is derived so a
/// 1920×1080 project gives a 16:9 plane. `None` preserves explicit Width/Height
/// and is used by the compiler's own unit tests.
pub fn card_world_with_aspect(n: &Node, aspect: Option<f32>) -> Mat4 {
    let translate = vec3_param(n, "translate");
    let rotate = vec3_param(n, "rotate");
    let mut width = n.f("width").max(1e-6);
    let height = n.f("height").max(1e-6);
    if let Some(aspect) = aspect {
        if n.b("project_ratio") && aspect.is_finite() && aspect > 1e-3 {
            width = height * aspect;
        }
    }
    let depth = n.f_or("scale_z", 1.0).max(1e-6);
    Mat4::from_trs(translate, rotate, Vec3::new(width, height, depth))
}

/// Read Bend from a `Card3D`. The radius is derived from the card's own local
/// size, before any parent transform, so an object under a `Transform3D` still
/// bends by the same amount in its own space.
fn bend_from_node(n: &Node, local_world: &Mat4) -> Bend {
    let axis = BendAxis::from_index(n.e("bend_axis"));
    let span = match axis {
        BendAxis::X => local_world.transform_vector(Vec3::Y).length(),
        BendAxis::Y => local_world.transform_vector(Vec3::X).length(),
    };
    Bend::new(n.f("bend_angle"), axis, n.f("bend_origin"), span)
}

/// Derive the glyph raster settings and the plane size of a `Text3D`. The
/// canvas is sized from the longest line and the line count, with a margin, so
/// centred/right-aligned text stays inside its plane. World size follows from
/// Resolution (pixels per world unit).
fn text_style(n: &Node) -> Option<(TextStyle, f32, f32)> {
    let body = n.t("body");
    if body.trim().is_empty() {
        return None;
    }
    let resolution = n.f("resolution").clamp(8.0, 256.0);
    let size = n.f("size").max(0.01);
    let px = (size * resolution).max(1.0);
    let spacing = n.f("character_spacing") * px;
    let line_spacing = n.f("line_spacing") * px;
    let shear = n.f("shear").clamp(-60.0, 60.0);
    let align = n.e("align").min(2);
    let lines = body.lines().count().max(1);
    let max_chars = body
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(1)
        .max(1);
    let texture_w = (px * 0.62 * max_chars as f32 + px * 2.0)
        .ceil()
        .clamp(16.0, 4096.0) as usize;
    let texture_h = (px * 1.45 * lines as f32 + px * 1.2)
        .ceil()
        .clamp(16.0, 4096.0) as usize;
    let anchor_x = match align {
        1 => texture_w as f32 * 0.5,
        2 => texture_w as f32,
        _ => px,
    };
    // Centre the block on the card, not on the first baseline. fontdue measures
    // downward from the baseline, so a single line needs the baseline slightly
    // below centre and extra lines push the first baseline back up.
    let line_height = px * 1.25 + line_spacing;
    let baseline = texture_h as f32 * 0.5
        - (lines.saturating_sub(1) as f32) * line_height * 0.5
        + px * 0.25;
    let colour = n.c("color");
    let style = TextStyle {
        body,
        font: n.t("font"),
        px,
        spacing,
        shear,
        line_spacing,
        colour,
        align,
        anchor_x,
        baseline,
        bold: n.b("bold"),
        underline: n.b("underline"),
        texture_w,
        texture_h,
    };
    Some((
        style,
        texture_w as f32 / resolution,
        texture_h as f32 / resolution,
    ))
}

/// The vector settings used by the mesh text path. Unlike `text_style`, this
/// does not depend on a raster canvas: `size` is already the world-space em
/// size and `resolution` only controls curve flattening.
fn text_mesh_style(n: &Node) -> Option<TextMeshStyle> {
    let body = n.t("body");
    if body.trim().is_empty() {
        return None;
    }
    Some(TextMeshStyle {
        body,
        font: n.t("font"),
        size: n.f("size").max(0.01),
        resolution: n.f("resolution").clamp(8.0, 256.0),
        spacing: n.f("character_spacing"),
        line_spacing: n.f("line_spacing"),
        shear: n.f("shear").clamp(-60.0, 60.0),
        align: n.e("align").min(2),
        extrude: n.f("extrude").max(0.0),
        bevel: n.f("bevel").max(0.0),
        bevel_resolution: n.i(TEXT_BEVEL_RESOLUTION_KEY).clamp(1, 16) as usize,
        bold: n.b("bold"),
        underline: n.b("underline"),
    })
}

/// Default material for a mesh text object.
///
/// `Unlit` is the default and reproduces the historical plate: the authored
/// colour is emitted directly, so a title reaches the image exactly as typed
/// even in a scene with no lights. `Lit` hands the text to the PBR path, where
/// 3D Lights colour it; a small emissive floor keeps it readable when the scene
/// has no light wired yet.
fn text_material(n: &Node) -> PbrMaterial {
    let mut colour = n.c("color");
    colour[3] = (colour[3] * n.f("opacity").clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let lit = n.e(TEXT_SHADING_KEY) == TEXT_SHADING_LIT;
    PbrMaterial {
        name: n.name.clone(),
        base_color: colour,
        metallic: 0.0,
        roughness: 0.65,
        emissive: if lit {
            [colour[0] * 0.22, colour[1] * 0.22, colour[2] * 0.22]
        } else {
            [colour[0], colour[1], colour[2]]
        },
        double_sided: n.b("double_sided"),
        ..PbrMaterial::default()
    }
}

/// A 3D Material wired into the node's Material socket. It defines the look,
/// but Opacity and Double Sided stay node controls: fading a title should not
/// require editing a shared material, and a shared material should not silently
/// make a single-sided text disappear from behind.
fn text_material_wired(n: &Node, mut material: PbrMaterial) -> PbrMaterial {
    let opacity = n.f("opacity").clamp(0.0, 1.0);
    material.base_color[3] = (material.base_color[3] * opacity).clamp(0.0, 1.0);
    material.double_sided = n.b("double_sided");
    material
}

/// Local placement of a 3D Text layer. `offset` pushes an extrusion layer
/// backwards along the text's own normal before the node's scale is applied.
pub fn text_world(n: &Node, parent: Mat4, width: f32, height: f32, offset: f32) -> Mat4 {
    let translate = vec3_param(n, "translate");
    let rotate = vec3_param(n, "rotate");
    let scale = Vec3::new(
        n.f("scale_x").max(1e-3),
        n.f("scale_y").max(1e-3),
        n.f("scale_z").max(1e-3),
    );
    let placement = Mat4::from_trs(
        translate,
        rotate,
        Vec3::new(width * scale.x, height * scale.y, scale.z),
    );
    let layer = Mat4::from_trs(Vec3::new(0.0, 0.0, -offset), Vec3::ZERO, Vec3::ONE);
    parent * placement * layer
}

/// Build the PBR description carried by a 3D Material node. The node is a data
/// source, so it never appears in the walk's geometry list; the 3D Model arm
/// calls this when its Material socket is wired.
pub fn material_from_node(n: &Node) -> PbrMaterial {
    let base = n.c("base_color");
    let emissive = n.c("emissive");
    let kind = n.e("material_type");
    let alpha = n.f("alpha_cutoff").clamp(0.0, 1.0);
    let scale = n.f("displacement_scale");
    let displacement = if scale.abs() > 1e-6 {
        Some(Displacement {
            scale,
            midlevel: n.f("displacement_midlevel").clamp(0.0, 1.0),
            direction: DisplacementDirection::from_index(n.e("displacement_direction")),
            height_texture: None,
        })
    } else {
        None
    };
    // A wired socket replaces its slider: the inspector greys that slider out,
    // so the material must not also apply it. Colour is neutralised to white
    // here because `albedo_at` multiplies it by the texel (the glTF rule that
    // imported models rely on). METAL and ROUGH need no such treatment: their
    // accessors ignore the scalar as soon as a plate is wired, which also keeps
    // the opt-in GPU preview shading with the authored scalar it can upload.
    let wired = MaterialSources::from_material(n);
    let base_color = if wired.color.is_some() {
        [1.0, 1.0, 1.0, 1.0]
    } else {
        [
            base[0].max(0.0),
            base[1].max(0.0),
            base[2].max(0.0),
            base[3].clamp(0.0, 1.0),
        ]
    };
    let metallic = if kind == 1 {
        0.0
    } else {
        n.f("metallic").clamp(0.0, 1.0)
    };
    let roughness = if kind == 1 {
        1.0
    } else {
        n.f("roughness").clamp(0.0, 1.0)
    };
    PbrMaterial {
        name: n.name.clone(),
        base_color,
        metallic,
        roughness,
        reflection: n.f_or("reflection", 1.0).clamp(0.0, 1.0),
        emissive: [
            emissive[0].max(0.0),
            emissive[1].max(0.0),
            emissive[2].max(0.0),
        ],
        double_sided: n.b("double_sided"),
        alpha_cutoff: if kind == 2 || alpha > 1e-4 { Some(alpha) } else { None },
        base_color_texture: None,
        metallic_texture: None,
        roughness_texture: None,
        cutoff_texture: None,
        displacement,
    }
}

/// The world transform a `Transform3D` describes.
pub fn transform_world(n: &Node) -> Mat4 {
    let translate = vec3_param(n, "translate");
    let rotate = vec3_param(n, "rotate");
    let scale = vec3_param(n, "scale");
    let scale = Vec3::new(
        if scale.x.abs() > 1e-6 { scale.x } else { 1.0 },
        if scale.y.abs() > 1e-6 { scale.y } else { 1.0 },
        if scale.z.abs() > 1e-6 { scale.z } else { 1.0 },
    );
    Mat4::from_trs(translate, rotate, scale)
}

/// VdbIn exposes one uniform Scale control rather than the three-axis scale
/// used by mesh nodes. Keeping it separate avoids silently reading missing
/// `scale_x/y/z` parameters and leaving the volume at its imported size.
fn volume_world(n: &Node) -> Mat4 {
    let translate = vec3_param(n, "translate");
    let scale = n.f("scale").max(1.0e-3);
    Mat4::from_trs(translate, Vec3::ZERO, Vec3::new(scale, scale, scale))
}

/// The camera a `Camera3D` describes.
pub fn camera_from_node(n: &Node) -> Camera {
    Camera {
        parent: Mat4::IDENTITY,
        translate: vec3_param(n, "translate"),
        rotate: vec3_param(n, "rotate"),
        scale: n.f("scale"),
        focal: n.f("focal"),
        aperture: n.f("aperture"),
        near: n.f("near"),
        far: n.f("far"),
        projection: Projection::from_index(n.e("projection")),
        ortho_height: n.f("ortho_height"),
        radial: [n.f("k1"), n.f("k2"), n.f("k3")],
        tangential: [n.f("p1"), n.f("p2")],
        principal: [n.f("cx"), n.f("cy")],
    }
}

/// The world transform a `Light3D` describes. Lights are point-like, so the
/// scale is uniform; it sizes the viewport icon and, for point lights, the
/// falloff range is stored separately.
pub fn light_world(n: &Node) -> Mat4 {
    let translate = vec3_param(n, "translate");
    let rotate = vec3_param(n, "rotate");
    let scale = n.f("scale").abs().max(1e-6);
    Mat4::from_trs(translate, rotate, Vec3::splat(scale))
}

/// Compile the scene feeding `scene_root`, optionally resolving a specific
/// camera from `camera_root`.
pub fn compile(g: &Graph, scene_root: Option<NodeId>, camera_root: Option<NodeId>) -> ScenePlan {
    compile_with_aspect(g, scene_root, camera_root, None)
}

/// Compile with a project aspect ratio. Passing `Some(aspect)` makes 3D Card
/// nodes with Project Ratio enabled use that ratio instead of their Width knob.
pub fn compile_with_aspect(
    g: &Graph,
    scene_root: Option<NodeId>,
    camera_root: Option<NodeId>,
    aspect: Option<f32>,
) -> ScenePlan {
    let mut plan = ScenePlan::default();
    let mut visited = HashSet::new();

    if let Some(root) = scene_root {
        if g.node(root).is_none() {
            plan.warnings.push("Scene input points at a node that is not in the graph".into());
        } else {
            walk(g, root, Mat4::IDENTITY, 0, &mut visited, &mut plan, aspect);
        }
    }

    // The Camera socket is a separate branch. Walk it too, so a camera wired
    // there is both found and available to `active_camera` by id.
    if let Some(root) = camera_root {
        let mut seen = HashSet::new();
        let mut branch = ScenePlan::default();
        if g.node(root).is_some() {
            walk(g, root, Mat4::IDENTITY, 0, &mut seen, &mut branch, aspect);
            for cam in branch.cameras {
                if !plan.cameras.iter().any(|c| c.node == cam.node) {
                    plan.cameras.push(cam);
                }
            }
            // Geometry hanging off the camera branch is not part of the scene;
            // drop it rather than rendering it from an accidental connection.
            plan.warnings.extend(branch.warnings);
        }
    }

    if plan.projectors.iter().filter(|p| p.enabled).count() > 1 {
        plan.warnings.push("multiple enabled Projector3D nodes; only the first is used".into());
    }
    if plan.cameras.is_empty() {
        plan.warnings.push("no Camera3D in the scene".into());
    }
    if plan.cards.is_empty()
        && plan.models.is_empty()
        && plan.texts.is_empty()
        && plan.emitters.is_empty()
        && plan.volumes.is_empty()
        && plan.warnings.is_empty()
    {
        plan.warnings.push("scene contains no plane objects or models".into());
    }
    plan
}

/// The camera explicitly assigned to a scene through a `Scene3D` hub's CAM
/// socket. Walk upstream of the scene root so a renderer does not need to know
/// which node in the branch is the hub. Returns `None` when no CAM is wired;
/// callers then fall back to the first camera in the compiled plan.
pub fn scene_camera(g: &Graph, scene_root: Option<NodeId>) -> Option<NodeId> {
    let root = scene_root?;
    let mut stack = vec![root];
    let mut seen = HashSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = g.node(id) else { continue };
        if n.kind == NodeKind::Scene3D {
            if let Some(cam) = n.inputs.get(SCENE_CAM_SLOT).copied().flatten() {
                if g.node(cam).map(|c| c.kind == NodeKind::Camera3D).unwrap_or(false) {
                    return Some(cam);
                }
                // A camera can sit under a Transform3D so the rig can move it.
                // Follow the CAM branch through transforms instead of falling
                // back to the first camera compiled from an unrelated input.
                let mut branch = vec![cam];
                let mut seen_branch = HashSet::new();
                while let Some(id) = branch.pop() {
                    if !seen_branch.insert(id) {
                        continue;
                    }
                    let Some(node) = g.node(id) else { continue };
                    if node.kind == NodeKind::Camera3D {
                        return Some(id);
                    }
                    branch.extend(node.inputs.iter().flatten().copied());
                }
            }
        }
        for child in n.inputs.iter().flatten() {
            stack.push(*child);
        }
    }
    None
}

/// A `Model3D` Cube used as the size reference for an imported VDB volume.
#[derive(Clone, Debug, PartialEq)]
pub struct CubeReference {
    /// Node name, shown in the VDB inspector and in the fit reference note.
    pub name: String,
    /// Largest edge of the Cube in world units.
    pub size: f32,
}

impl CubeReference {
    /// Short label such as `Cube1 (3.00 u)`.
    pub fn label(&self) -> String {
        format!("{} ({:.2} u)", self.name, self.size)
    }
}

/// Every node reachable from `start` by following input sockets, including
/// `start` itself. Cycles and diamonds are visited once.
fn reachable_inputs(g: &Graph, start: NodeId) -> HashSet<NodeId> {
    let mut seen = HashSet::new();
    let mut stack = vec![start];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(n) = g.node(id) {
            stack.extend(n.inputs.iter().flatten().copied());
        }
    }
    seen
}

/// Largest axis scale a node's transform applies to its geometry.
fn node_max_scale(n: &Node) -> f32 {
    [n.f("scale_x"), n.f("scale_y"), n.f("scale_z")]
        .into_iter()
        .map(f32::abs)
        .fold(0.0f32, f32::max)
        .max(1.0e-6)
}

/// Scale contributed by the `Transform3D` ancestors above `id`.
///
/// Only `Transform3D` nodes pass a transform down to their children, so the
/// climb stops at any other kind. A `Scene3D` hub is passed through only when
/// it inherits its parent transform; otherwise it resets the stack to identity.
fn ancestor_scale(g: &Graph, id: NodeId) -> f32 {
    let mut scale = 1.0f32;
    let mut current = id;
    let mut seen = HashSet::new();
    seen.insert(id);
    loop {
        let parent = g.nodes.iter().find(|n| {
            (n.kind == NodeKind::Transform3D
                || (n.kind == NodeKind::Scene3D && n.b("inherit")))
                && !seen.contains(&n.id)
                && n.inputs.iter().flatten().any(|child| *child == current)
        });
        let Some(parent) = parent else { break };
        seen.insert(parent.id);
        if parent.kind == NodeKind::Transform3D {
            scale *= node_max_scale(parent);
        }
        current = parent.id;
    }
    scale
}

/// The visible `Model3D` Cube that sizes a VDB volume imported into the scene.
///
/// A Cube primitive has `primitive_size` as its longest edge; the node's own
/// scale and any `Transform3D` ancestors scale that edge. The search prefers a
/// Cube that shares a `Scene3D` hub with the volume (so a second scene's Cube
/// does not win), then falls back to the first visible Cube in the project.
/// Invisible Cubes, `File` models, Planes and Spheres are ignored.
pub fn scene_cube_reference(g: &Graph, vdb: NodeId) -> Option<CubeReference> {
    let is_cube = |n: &Node| {
        n.kind == NodeKind::Model3D
            && n.b("visible")
            && n.e("primitive") == Primitive::Cube.index()
    };
    let hubs: Vec<HashSet<NodeId>> = g
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Scene3D)
        .map(|n| reachable_inputs(g, n.id))
        .filter(|set| set.contains(&vdb))
        .collect();
    let pick = g
        .nodes
        .iter()
        .find(|n| is_cube(n) && hubs.iter().any(|set| set.contains(&n.id)))
        .or_else(|| g.nodes.iter().find(|n| is_cube(n)))?;
    let size = pick.f("primitive_size").abs() * node_max_scale(pick) * ancestor_scale(g, pick.id);
    if !size.is_finite() || size <= 1.0e-4 {
        return None;
    }
    Some(CubeReference {
        name: pick.name.clone(),
        size,
    })
}

fn walk(
    g: &Graph,
    id: NodeId,
    parent: Mat4,
    depth: usize,
    visited: &mut HashSet<NodeId>,
    plan: &mut ScenePlan,
    aspect: Option<f32>,
) {
    if depth > MAX_DEPTH {
        plan.warnings.push(format!("scene graph deeper than {MAX_DEPTH} nodes"));
        return;
    }
    if !visited.insert(id) {
        // Already walked on this branch: either a cycle or a diamond. A diamond
        // is normal (two cards merged downstream), so this is not an error.
        return;
    }
    let Some(n) = g.node(id) else { return };
    if !n.kind.is_creatable() {
        // A gated workstream stays in the graph model so old projects load,
        // but Master does not simulate or draw it. Skipping the subtree is
        // safe here: all three gated kinds are leaves.
        plan.warnings.push(format!(
            "{} is disabled in this build",
            n.kind.display_name()
        ));
        return;
    }

    let mut child_parent = parent;
    match n.kind {
        NodeKind::Card3D => {
            let local_world = card_world_with_aspect(n, aspect);
            let bend = bend_from_node(n, &local_world);
            plan.cards.push(CompiledCard {
                node: n.id,
                name: n.name.clone(),
                world: parent * local_world,
                parent,
                texture_source: n.inputs.first().copied().flatten(),
                text: None,
                tint: [1.0, 1.0, 1.0],
                opacity: n.f("opacity").clamp(0.0, 1.0),
                double_sided: n.b("double_sided"),
                subdiv_x: n.i("subdiv_x").max(1) as usize,
                subdiv_y: n.i("subdiv_y").max(1) as usize,
                bend,
            });
        }
        NodeKind::Text3D => {
            // A 3D Material on the Material socket replaces the flat colour with
            // a full PBR description. Its channels are node ids: only the
            // renderer has the graph and the frame needed to resolve them.
            let material_node = n
                .inputs
                .get(TEXT_MATERIAL_SLOT)
                .copied()
                .flatten()
                .and_then(|id| g.node(id))
                .filter(|src| src.kind == NodeKind::Material3D);
            let sources = material_node
                .map(MaterialSources::from_material)
                .unwrap_or_default();
            // New projects use real glyph geometry. Projects written before the
            // mesh path keep their old layered plates until the user switches
            // Geometry to Mesh, so opening an old comp does not silently change
            // its render.
            if n.e("geometry") != TEXT_GEOMETRY_LEGACY {
                if let Some(style) = text_mesh_style(n) {
                    if let Some(mesh) = text_mesh::build(&style) {
                        let material = match material_node {
                            Some(src) => {
                                text_material_wired(n, material_from_node(src))
                            }
                            None => text_material(n),
                        };
                        plan.texts.push(CompiledText {
                            node: n.id,
                            name: n.name.clone(),
                            mesh,
                            world: parent * transform_world(n),
                            parent,
                            material,
                            sources,
                            // A wired material is a PBR description: shading it
                            // unlit would ignore the very channels it brings.
                            lit: material_node.is_some()
                                || n.e(TEXT_SHADING_KEY) == TEXT_SHADING_LIT,
                        });
                        return;
                    }
                    plan.warnings.push(format!(
                        "3D Text {}: glyph outlines could not be meshed; using legacy plates",
                        n.name
                    ));
                }
            } else if material_node.is_some() {
                plan.warnings.push(format!(
                    "3D Text {}: Geometry is Legacy, so its 3D Material is ignored; set Geometry to Mesh",
                    n.name
                ));
            }
            let Some((style, width, height)) = text_style(n) else { return };
            let extrude = n.f("extrude").max(0.0);
            let bevel = n.f("bevel").max(0.0);
            let layers = (extrude / 0.05).ceil().max(1.0).min(8.0) as usize;
            let opacity = n.f("opacity").clamp(0.0, 1.0);
            let double_sided = n.b("double_sided");
            for layer in 0..layers {
                let t = if layers > 1 {
                    layer as f32 / (layers - 1) as f32
                } else {
                    0.0
                };
                let shade = (1.0 - 0.35 * t + bevel * 0.03 * t).clamp(0.25, 1.2);
                plan.cards.push(CompiledCard {
                    node: n.id,
                    name: n.name.clone(),
                    world: text_world(n, parent, width, height, extrude * t),
                    parent,
                    texture_source: None,
                    text: Some(style.clone()),
                    tint: [shade, shade, shade],
                    opacity,
                    double_sided,
                    subdiv_x: 1,
                    subdiv_y: 1,
                    bend: Bend::OFF,
                });
            }
        }
        NodeKind::Particle3D => {
            plan.emitters.push(CompiledEmitter {
                node: n.id,
                name: n.name.clone(),
                config: EmitterConfig::from_node(n),
                scale: n.f("scale").max(1e-3),
                face_camera: n
                    .param("face_camera")
                    .map_or(true, |p| p.value.as_bool()),
                blend_additive: n.i("blend") == 0,
                simulation_start: n.i("simulation_start").max(0),
                motion_blur: n.f("motion_blur").max(0.0),
                texture_source: n.inputs.first().copied().flatten(),
                parent,
            });
        }
        NodeKind::VdbIn => {
            // Volumes are scene data, resolved one frame at a time by the
            // renderer's bounded cache. No pixels or files are touched here.
            let smoke = n.c("smoke_color");
            let fire = n.c("fire_color");
            plan.volumes.push(CompiledVolume {
                node: n.id,
                name: n.name.clone(),
                path: n.t("path"),
                sequence: n.b("sequence"),
                seq_first: n.i("seq_first"),
                seq_last: n.i("seq_last"),
                seq_step: n.i("seq_step"),
                seq_start: n.i("seq_start"),
                grids: n.t("grids"),
                density_grid: n.t("density_grid"),
                emission_grid: n.t("emission_grid"),
                emission_mode: n.e("emission_mode"),
                emission_gain: n.f("emission_gain").max(0.0),
                fire_intensity: n.f("fire_intensity").max(0.0),
                smoke: [smoke[0], smoke[1], smoke[2]],
                fire: [fire[0], fire[1], fire[2]],
                temperature_grid: n.t("temperature_grid"),
                temperature_scale: n.f("temperature_scale").max(0.01),
                rgb_grids: [n.t("red_grid"), n.t("green_grid"), n.t("blue_grid")],
                density_threshold: n.f("density_threshold").max(0.0),
                density_gamma: n.f("density_gamma").max(0.01),
                density_scale: n.f("density_scale").max(0.0),
                density_mode: super::volume::DensityNormalization::from_params(n.e("vdb_density_mode"), n.f("vdb_density_reference")),
                quality: super::volume::VolumeQuality::from_index(n.e("vdb_quality")),
                solo: n.e("vdb_solo"),
                lighting: n.f("vdb_lighting").clamp(0.0, 4.0),
                self_shadow: n.f("vdb_self_shadow").clamp(0.0, 1.0),
                anisotropy: n.f("vdb_anisotropy").clamp(-0.9, 0.9),
                multi_scatter: n.f("vdb_multi_scatter").clamp(0.0, 1.0),
                vector_grid: n.t("vdb_vector_grid"),
                velocity_streaks: n.f("vdb_velocity_streaks").clamp(0.0, 2.0),
                steps: n.i("volume_steps").clamp(1, 256) as usize,
                coordinate_system: n.e("coordinate_system"),
                cache_frames: n.i("cache_frames").max(1) as usize,
                scale: n.f("scale").max(1.0e-3),
                placement: n.e("vdb_placement"),
                reference_pivot: vec3_param(n, "vdb_pivot"),
                // Embergen and Blender store VDBs Z-up; Noda's 3D scene uses
                // Y-up. Apply the node's own translate/scale first, then the
                // axis conversion in local space. This is what makes the
                // VdbIn Scale control usable on large imported explosions.
                parent: {
                    let world = parent * volume_world(n);
                    if n.e("coordinate_system") == 0 {
                        world * Mat4::rotation_x(-90.0)
                    } else {
                        world
                    }
                },
            });
        }
        NodeKind::Scene3D => {
            // The hub itself carries no geometry; every Object socket is
            // walked with the parent transform unless the artist opted out.
            // This lets one scene be instanced into a rig without inheriting
            // the rig's placement.
            if !n.b("inherit") {
                child_parent = Mat4::IDENTITY;
            }
        }
        NodeKind::Transform3D => {
            let world = parent * transform_world(n);
            plan.transforms.push(CompiledTransform {
                node: n.id,
                name: n.name.clone(),
                world,
                parent,
            });
            child_parent = world;
        }
        NodeKind::Camera3D => {
            // A camera is a data node, but it still inherits every Axis above
            // it. Compose the parent here so the renderer, frustum drawing,
            // icon and gizmo all agree on where the lens actually is.
            let mut camera = camera_from_node(n);
            camera.parent = parent;
            plan.cameras.push(CompiledCamera {
                node: n.id,
                name: n.name.clone(),
                camera,
            });
        }
        NodeKind::Projector3D => {
            // Like a 3D Camera, a 3D Projector is a lens carried by the scene.
            // Its IMG plate is resolved by the renderer at the current frame;
            // compiling only the lens keeps this pass independent of pixels.
            let mut camera = camera_from_node(n);
            camera.parent = parent;
            plan.projectors.push(CompiledProjector {
                node: n.id,
                name: n.name.clone(),
                enabled: n.b("enabled"),
                camera,
                texture_source: n.inputs.first().copied().flatten(),
                opacity: n.f("opacity").clamp(0.0, 1.0),
            });
        }
        NodeKind::Model3D => {
            if n.b("visible") {
                let material_node = n
                    .inputs
                    .get(MODEL_MATERIAL_SLOT)
                    .copied()
                    .flatten()
                    .and_then(|id| g.node(id))
                    .filter(|src| src.kind == NodeKind::Material3D);
                let sources = material_node
                    .map(MaterialSources::from_material)
                    .unwrap_or_default();
                let material = material_node.map(material_from_node);
                let primitive = Primitive::from_index(n.e("primitive"));
                let loaded = if primitive.is_file() {
                    let path = n.t("model_path");
                    if path.is_empty() {
                        plan.warnings.push(format!("{} has no model file", n.name));
                        None
                    } else {
                        match load_model(std::path::Path::new(&path)) {
                            Ok(model) if !model.is_empty() => Some(model),
                            Ok(_) => {
                                plan.warnings
                                    .push(format!("{}: model has no triangles", n.name));
                                None
                            }
                            Err(e) => {
                                plan.warnings.push(format!("{}: {e}", n.name));
                                None
                            }
                        }
                    }
                } else {
                    super::primitives::model(
                        primitive,
                        n.f("primitive_size"),
                        n.i("primitive_detail").max(1) as u32,
                        &n.name,
                    )
                    .map(Arc::new)
                };
                if let Some(model) = loaded {
                    plan.models.push(CompiledModel {
                        node: n.id,
                        name: n.name.clone(),
                        model,
                        world: parent * transform_world(n),
                        material,
                        sources,
                    });
                }
            }
        }
        NodeKind::Light3D => {
            let colour = n.c("color");
            let kind = LightKind::from_index(n.e("light_type"));
            let hdri_path = crate::engine::clean_path(&n.t("hdri_path"));
            let hdri_rotation = n.f("hdri_rotation");
            let hdri_samples = n.i("hdri_samples").clamp(1, 256) as usize;
            let hdri_specular = n.f("hdri_specular").max(0.0);
            let hdri_ao_strength = n.f("hdri_ao_strength").clamp(0.0, 1.0);
            let hdri_ao_samples = n.i("hdri_ao_samples").clamp(1, 16) as usize;
            let hdri_ao_radius = n.f("hdri_ao_radius").max(0.01);
            let hdri_map = if kind == LightKind::Hdri {
                if hdri_path.trim().is_empty() {
                    plan.warnings.push(format!("{} has no HDRI file", n.name));
                    None
                } else {
                    match HdriMap::cached_load(&hdri_path) {
                        Ok(map) => Some(map),
                        Err(e) => {
                            plan.warnings.push(format!("{}: {e}", n.name));
                            None
                        }
                    }
                }
            } else {
                None
            };
            plan.lights.push(CompiledLight {
                node: n.id,
                name: n.name.clone(),
                kind,
                colour: [colour[0].max(0.0), colour[1].max(0.0), colour[2].max(0.0)],
                intensity: n.f("intensity").max(0.0),
                range: n.f("range").max(1e-3),
                world: parent * light_world(n),
                area_width: n.f("area_width").max(0.01),
                area_height: n.f("area_height").max(0.01),
                area_samples: n.i("area_samples").clamp(1, 16) as usize,
                spot_angle: n.f("spot_angle").clamp(1.0, 89.0),
                spot_penumbra: n.f("spot_penumbra").clamp(0.0, 0.95),
                hdri_path,
                hdri_rotation,
                hdri_samples,
                hdri_specular,
                hdri_ao_strength,
                hdri_ao_samples,
                hdri_ao_radius,
                hdri_map,
                cast_shadow: n.b("cast_shadow"),
                self_shadow: n.b("self_shadow"),
                shadow_softness: n.f("shadow_softness").max(0.0),
                shadow_bias: n.f("shadow_bias").max(0.0),
                link_mode: LightLinkMode::from_index(n.e("link_mode")),
                link_targets: n
                    .t("link_objects")
                    .split(|c| c == ',' || c == ';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect(),
            });
        }
        _ => {}
    }

    for slot in &n.inputs {
        if let Some(child) = *slot {
            walk(g, child, child_parent, depth + 1, visited, plan, aspect);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Value;

    fn add(g: &mut Graph, kind: NodeKind, name: &str) -> NodeId {
        g.add_node_named(kind, name, [0.0, 0.0])
    }

    fn set(g: &mut Graph, id: NodeId, key: &str, value: f32) {
        if let Some(n) = g.node_mut(id) {
            if let Some(p) = n.params.iter_mut().find(|p| p.key == key) {
                p.value = Value::Float(value);
            }
        }
    }

    fn set_bool(g: &mut Graph, id: NodeId, key: &str, value: bool) {
        if let Some(n) = g.node_mut(id) {
            if let Some(p) = n.params.iter_mut().find(|p| p.key == key) {
                p.value = Value::Bool(value);
            }
        }
    }

    fn set_text(g: &mut Graph, id: NodeId, key: &str, value: &str) {
        if let Some(n) = g.node_mut(id) {
            if let Some(p) = n.params.iter_mut().find(|p| p.key == key) {
                p.value = Value::Text(value.to_string());
            }
        }
    }

    fn set_int(g: &mut Graph, id: NodeId, key: &str, value: i32) {
        if let Some(n) = g.node_mut(id) {
            if let Some(p) = n.params.iter_mut().find(|p| p.key == key) {
                p.value = Value::Int(value);
            }
        }
    }

    /// Wire a connection by writing the socket table directly. The public
    /// `Graph::connect` refuses cycles, and one of the tests needs to build one.
    fn connect(g: &mut Graph, from: NodeId, to: NodeId, slot: usize) {
        if let Some(n) = g.node_mut(to) {
            n.inputs[slot] = Some(from);
        }
    }

    #[test]
    fn a_lone_card_compiles_with_its_own_transform() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Card");
        set(&mut g, card, "translate_x", 3.0);
        set(&mut g, card, "width", 4.0);
        set(&mut g, card, "height", 2.0);

        let plan = compile(&g, Some(card), None);
        assert_eq!(plan.cards.len(), 1);
        let c = &plan.cards[0];
        assert_eq!(c.node, card);
        assert_eq!(c.name, "Card");
        // The quad is scaled to 4×2 and then moved, so the +X corner lands at
        // x = 3 + 2.
        let corner = c.world.transform_point(Vec3::new(0.5, 0.0, 0.0));
        assert!((corner.x - 5.0).abs() < 1e-5, "{corner:?}");
        assert!((corner.y - 0.0).abs() < 1e-5, "{corner:?}");
    }

    /// A `Transform3D` must apply to the cards below it, and to nothing else.
    #[test]
    fn transform3d_applies_to_its_subtree_only() {
        let mut g = Graph::new();
        let inside = add(&mut g, NodeKind::Card3D, "Inside");
        let outside = add(&mut g, NodeKind::Card3D, "Outside");
        let xform = add(&mut g, NodeKind::Transform3D, "Axis");
        set(&mut g, xform, "translate_x", 10.0);
        connect(&mut g, inside, xform, 0);

        // Both branches feed the render through a Merge.
        let merge = add(&mut g, NodeKind::Merge, "Merge");
        connect(&mut g, xform, merge, 0);
        connect(&mut g, outside, merge, 1);

        let plan = compile(&g, Some(merge), None);
        assert_eq!(plan.cards.len(), 2);

        let moved = plan.cards.iter().find(|c| c.node == inside).unwrap();
        let still = plan.cards.iter().find(|c| c.node == outside).unwrap();
        let a = moved.world.transform_point(Vec3::ZERO);
        let b = still.world.transform_point(Vec3::ZERO);
        assert!((a.x - 10.0).abs() < 1e-5, "inside should move: {a:?}");
        assert!(b.x.abs() < 1e-5, "outside must not move: {b:?}");
    }

    /// Nested transforms compose in order, parent first.
    #[test]
    fn nested_transforms_compose() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Card");
        let inner = add(&mut g, NodeKind::Transform3D, "Inner");
        let outer = add(&mut g, NodeKind::Transform3D, "Outer");
        set(&mut g, inner, "translate_x", 1.0);
        set(&mut g, outer, "translate_x", 10.0);
        connect(&mut g, card, inner, 0);
        connect(&mut g, inner, outer, 0);

        let plan = compile(&g, Some(outer), None);
        assert_eq!(plan.cards.len(), 1);
        let p = plan.cards[0].world.transform_point(Vec3::ZERO);
        assert!((p.x - 11.0).abs() < 1e-5, "{p:?}");
    }

    /// A `Transform3D` rotation must rotate the card's position as well as its
    /// orientation, because the card's own transform is composed under it.
    #[test]
    fn transform3d_rotation_orbits_the_card() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Card");
        set(&mut g, card, "translate_x", 5.0);
        let xform = add(&mut g, NodeKind::Transform3D, "Axis");
        set(&mut g, xform, "rotate_z", 90.0);
        connect(&mut g, card, xform, 0);

        let plan = compile(&g, Some(xform), None);
        let p = plan.cards[0].world.transform_point(Vec3::ZERO);
        assert!(p.x.abs() < 1e-4, "should orbit onto +Y: {p:?}");
        assert!((p.y - 5.0).abs() < 1e-4, "should orbit onto +Y: {p:?}");
    }

    /// A cycle must be reported and must terminate.
    #[test]
    fn cycles_are_not_followed() {
        let mut g = Graph::new();
        let a = add(&mut g, NodeKind::Transform3D, "A");
        let b = add(&mut g, NodeKind::Transform3D, "B");
        connect(&mut g, b, a, 0);
        connect(&mut g, a, b, 0);

        let plan = compile(&g, Some(a), None);
        // The walk visits each node once and stops.
        assert!(plan.cards.is_empty());
        assert!(plan.warnings.iter().any(|w| w.contains("no Camera3D")));
    }

    /// A diamond (one card merged twice) must not double-count the card.
    #[test]
    fn a_shared_card_is_counted_once() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Card");
        let merge = add(&mut g, NodeKind::Merge, "Merge");
        connect(&mut g, card, merge, 0);
        connect(&mut g, card, merge, 1);
        let plan = compile(&g, Some(merge), None);
        assert_eq!(plan.cards.len(), 1);
    }

    #[test]
    fn cameras_are_found_in_the_scene_and_on_the_camera_socket() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Card");
        let in_scene = add(&mut g, NodeKind::Camera3D, "InScene");
        let on_socket = add(&mut g, NodeKind::Camera3D, "OnSocket");
        set(&mut g, on_socket, "focal", 85.0);

        let merge = add(&mut g, NodeKind::Merge, "Merge");
        connect(&mut g, card, merge, 0);
        connect(&mut g, in_scene, merge, 1);

        let plan = compile(&g, Some(merge), Some(on_socket));
        assert_eq!(plan.cameras.len(), 2);
        // The socket camera wins when it is named explicitly.
        let active = plan.active_camera(Some(on_socket)).unwrap();
        assert_eq!(active.node, on_socket);
        assert!((active.camera.focal - 85.0).abs() < 1e-4);
        // Without a preference the first camera in the scene is used.
        assert_eq!(plan.active_camera(None).unwrap().node, in_scene);
    }

    #[test]
    fn a_missing_camera_is_reported() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Card");
        let plan = compile(&g, Some(card), None);
        assert_eq!(plan.cards.len(), 1);
        assert!(plan.cameras.is_empty());
        assert!(plan.warnings.iter().any(|w| w.contains("no Camera3D")));
        assert!(plan.active_camera(None).is_none());
    }

    #[test]
    fn an_empty_scene_is_reported() {
        let g = Graph::new();
        let plan = compile(&g, None, None);
        assert!(plan.cards.is_empty());
        assert!(plan.warnings.iter().any(|w| w.contains("no Camera3D")));
    }

    /// The camera's node parameters must land in the camera model unchanged.
    #[test]
    fn camera_parameters_map_onto_the_camera_model() {
        let mut g = Graph::new();
        let cam = add(&mut g, NodeKind::Camera3D, "Cam");
        set(&mut g, cam, "translate_x", 2.0);
        set(&mut g, cam, "translate_y", -3.0);
        set(&mut g, cam, "translate_z", 12.0);
        set(&mut g, cam, "rotate_y", 30.0);
        set(&mut g, cam, "focal", 35.0);
        set(&mut g, cam, "aperture", 24.5);
        set(&mut g, cam, "near", 0.5);
        set(&mut g, cam, "far", 500.0);
        set(&mut g, cam, "ortho_height", 24.0);
        g.node_mut(cam).unwrap().param_mut("projection").unwrap().value =
            crate::model::Value::Int(1);

        let plan = compile(&g, Some(cam), None);
        let c = &plan.cameras[0].camera;
        assert_eq!(c.translate, Vec3::new(2.0, -3.0, 12.0));
        assert!((c.rotate.y - 30.0).abs() < 1e-6);
        assert!((c.focal - 35.0).abs() < 1e-6);
        assert!((c.aperture - 24.5).abs() < 1e-6);
        assert!((c.near - 0.5).abs() < 1e-6);
        assert!((c.far - 500.0).abs() < 1e-6);
        assert!((c.ortho_height - 24.0).abs() < 1e-6);
        assert_eq!(c.projection, Projection::Orthographic);
    }

    #[test]
    fn projector_parameters_plate_and_parent_transform_reach_the_plan() {
        let mut g = Graph::new();
        let plate = add(&mut g, NodeKind::Background, "Plate");
        let projector = add(&mut g, NodeKind::Projector3D, "Projection");
        let rig = add(&mut g, NodeKind::Transform3D, "Rig");
        let scene = add(&mut g, NodeKind::Scene3D, "Scene");
        set(&mut g, rig, "translate_x", 4.0);
        // The projector's own transform is authored in exactly the same
        // Translate / Rotate / Scale knobs as 3D Camera.
        set(&mut g, projector, "translate_x", 2.0);
        set(&mut g, projector, "translate_z", -3.0);
        set(&mut g, projector, "rotate_z", 15.0);
        set(&mut g, projector, "scale", 1.5);
        set(&mut g, projector, "focal", 85.0);
        set(&mut g, projector, "near", 0.5);
        set(&mut g, projector, "far", 500.0);
        set(&mut g, projector, "opacity", 0.25);
        connect(&mut g, plate, projector, 0);
        connect(&mut g, projector, rig, 0);
        connect(&mut g, rig, scene, 1);

        let plan = compile(&g, Some(scene), None);
        assert_eq!(plan.projectors.len(), 1);
        let compiled = plan.active_projector().unwrap();
        assert_eq!(compiled.node, projector);
        assert!(compiled.enabled);
        assert_eq!(compiled.texture_source, Some(plate));
        assert!((compiled.opacity - 0.25).abs() < 1e-6);
        assert!((compiled.camera.focal - 85.0).abs() < 1e-6);
        assert!((compiled.camera.near - 0.5).abs() < 1e-6);
        assert!((compiled.camera.far - 500.0).abs() < 1e-6);
        assert!((compiled.camera.translate.x - 2.0).abs() < 1e-6);
        assert!((compiled.camera.translate.z + 3.0).abs() < 1e-6);
        assert!((compiled.camera.rotate.z - 15.0).abs() < 1e-6);
        assert!((compiled.camera.scale - 1.5).abs() < 1e-6);
        assert!((compiled.camera.position().x - 6.0).abs() < 1e-5);

        set_bool(&mut g, projector, "enabled", false);
        let plan = compile(&g, Some(scene), None);
        assert_eq!(plan.projectors.len(), 1, "disabled icons still compile");
        assert!(plan.active_projector().is_none());
    }

    /// Card opacity and double-sidedness must survive compilation.
    #[test]
    fn card_options_are_carried_through() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Card");
        set(&mut g, card, "opacity", 0.25);
        set_bool(&mut g, card, "double_sided", true);
        let plan = compile(&g, Some(card), None);
        assert!((plan.cards[0].opacity - 0.25).abs() < 1e-6);
        assert!(plan.cards[0].double_sided);
    }

    /// The compiled parent transform must exclude the card's own placement, so
    /// a gizmo can turn a world-space drag into the space the knobs act in.
    #[test]
    fn the_parent_transform_excludes_the_cards_own_placement() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Card");
        set(&mut g, card, "translate_x", 5.0);
        let axis = add(&mut g, NodeKind::Transform3D, "Axis");
        set(&mut g, axis, "rotate_z", 90.0);
        connect(&mut g, card, axis, 0);

        let plan = compile(&g, Some(axis), None);
        let c = &plan.cards[0];
        // The card's own +X offset is gone from the parent.
        let parent_origin = c.parent.transform_point(Vec3::ZERO);
        assert!(parent_origin.length() < 1e-5, "{parent_origin:?}");
        // The parent's +X axis has been rotated onto +Y.
        let x = c.parent.transform_vector(Vec3::X);
        assert!(x.x.abs() < 1e-5 && (x.y - 1.0).abs() < 1e-5, "{x:?}");
        // Composing the parent with the card still gives the full world matrix.
        let p = c.world.transform_point(Vec3::ZERO);
        assert!((p.y - 5.0).abs() < 1e-4, "{p:?}");
    }

    /// A card's texture source is its input socket, not its own node id.
    #[test]
    fn card_texture_source_is_its_input() {
        let mut g = Graph::new();
        let src = add(&mut g, NodeKind::Background, "Plate");
        let card = add(&mut g, NodeKind::Card3D, "Card");
        connect(&mut g, src, card, 0);

        let plan = compile(&g, Some(card), None);
        assert_eq!(plan.cards[0].texture_source, Some(src));

        let bare = add(&mut g, NodeKind::Card3D, "Bare");
        let plan = compile(&g, Some(bare), None);
        assert_eq!(plan.cards[0].texture_source, None);
    }

    /// Cards reached through an ordinary 2D operator are still part of the
    /// scene: a Null or a Grade in the middle must not hide geometry.
    #[test]
    fn cards_are_found_through_non_3d_nodes() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Card");
        let null = add(&mut g, NodeKind::Null, "Bend");
        let grade = add(&mut g, NodeKind::Grade, "Grade");
        connect(&mut g, card, null, 0);
        connect(&mut g, null, grade, 0);

        let plan = compile(&g, Some(grade), None);
        assert_eq!(plan.cards.len(), 1);
        assert_eq!(plan.cards[0].node, card);
    }

    /// A 3D Scene is the explicit gather point: every Object socket is read,
    /// and a camera connected into the hub is available to the render.
    #[test]
    fn scene_hub_gathers_planes_transforms_and_cameras() {
        let mut g = Graph::new();
        let back = add(&mut g, NodeKind::Card3D, "Back Plane");
        let front = add(&mut g, NodeKind::Card3D, "Front Plane");
        let axis = add(&mut g, NodeKind::Transform3D, "Axis");
        set(&mut g, axis, "translate_z", 2.0);
        let camera = add(&mut g, NodeKind::Camera3D, "Camera");
        let scene = add(&mut g, NodeKind::Scene3D, "Scene");
        g.node_mut(scene).unwrap().set_scene_inputs(3);

        connect(&mut g, back, scene, 0);
        connect(&mut g, front, axis, 0);
        connect(&mut g, axis, scene, 1);
        connect(&mut g, camera, scene, 2);

        // Without the hub, the render root would need a 2D Merge to combine
        // the two branches. With it, one socket is enough.
        let plan = compile(&g, Some(scene), None);
        assert_eq!(plan.cards.len(), 2);
        assert_eq!(plan.cameras.len(), 1);
        assert_eq!(plan.active_camera(None).unwrap().node, camera);
        let elevated = plan.cards.iter().find(|c| c.node == front).unwrap();
        assert!((elevated.parent.0[2][3] - 2.0).abs() < 1e-4);
        let flat = plan.cards.iter().find(|c| c.node == back).unwrap();
        assert!(flat.parent.0[2][3].abs() < 1e-4);

        // The hub has no geometry of its own and no warning is expected.
        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
    }

    #[test]
    fn nested_scene_hubs_are_flattened_once() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Plane");
        let inner = add(&mut g, NodeKind::Scene3D, "Inner");
        let outer = add(&mut g, NodeKind::Scene3D, "Outer");
        connect(&mut g, card, inner, 0);
        connect(&mut g, inner, outer, 0);

        let plan = compile(&g, Some(outer), None);
        assert_eq!(plan.cards.len(), 1, "a hub must not duplicate its contents");
    }

    #[test]
    fn a_scene_hub_can_opt_out_of_an_upstream_transform() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Plane");
        let axis = add(&mut g, NodeKind::Transform3D, "Rig");
        set(&mut g, axis, "translate_x", 7.0);
        let scene = add(&mut g, NodeKind::Scene3D, "Scene");
        set_bool(&mut g, scene, "inherit", false);
        connect(&mut g, card, scene, 0);
        connect(&mut g, scene, axis, 0);

        set_bool(&mut g, scene, "inherit", true);
        let inherited = compile(&g, Some(axis), None);
        assert!((inherited.cards[0].parent.0[0][3] - 7.0).abs() < 1e-4);

        set_bool(&mut g, scene, "inherit", false);
        let plan = compile(&g, Some(axis), None);
        assert!(plan.cards[0].parent.0[0][3].abs() < 1e-4);
    }

    #[test]
    fn cube_reference_uses_the_scene_cube_size_and_scale() {
        let mut g = Graph::new();
        let scene = add(&mut g, NodeKind::Scene3D, "Scene");
        // A larger Cube in another scene is added first and must lose to the
        // Cube that shares the volume's hub.
        let other_scene = add(&mut g, NodeKind::Scene3D, "OtherScene");
        let other_cube = add(&mut g, NodeKind::Model3D, "OtherCube");
        set_int(&mut g, other_cube, "primitive", Primitive::Cube.index() as i32);
        set(&mut g, other_cube, "primitive_size", 10.0);
        connect(&mut g, other_cube, other_scene, 0);

        let cube = add(&mut g, NodeKind::Model3D, "Cube1");
        set_int(&mut g, cube, "primitive", Primitive::Cube.index() as i32);
        set(&mut g, cube, "primitive_size", 3.0);
        set(&mut g, cube, "scale_x", 2.0);
        let vdb = add(&mut g, NodeKind::VdbIn, "Smoke");
        connect(&mut g, cube, scene, 1);
        connect(&mut g, vdb, scene, 2);

        let reference = scene_cube_reference(&g, vdb).expect("scene Cube is found");
        assert_eq!(reference.name, "Cube1");
        assert!((reference.size - 6.0).abs() < 1e-5, "{}", reference.size);
        assert_eq!(reference.label(), "Cube1 (6.00 u)");

        // A scaled Transform3D above the Cube scales the reference edge.
        let rig = add(&mut g, NodeKind::Transform3D, "Rig");
        set(&mut g, rig, "scale_x", 0.5);
        set(&mut g, rig, "scale_y", 0.5);
        set(&mut g, rig, "scale_z", 0.5);
        connect(&mut g, cube, rig, 0);
        connect(&mut g, rig, scene, 1);
        let scaled = scene_cube_reference(&g, vdb).expect("rigged Cube is found");
        assert!((scaled.size - 3.0).abs() < 1e-5, "{}", scaled.size);

        // Non-Cube primitives and hidden Cubes are not references.
        set_int(&mut g, cube, "primitive", Primitive::Sphere.index() as i32);
        let sphere = scene_cube_reference(&g, vdb).expect("falls back to the other Cube");
        assert_eq!(sphere.name, "OtherCube");
        set_int(&mut g, other_cube, "primitive", Primitive::Plane.index() as i32);
        assert!(scene_cube_reference(&g, vdb).is_none());

        set_int(&mut g, cube, "primitive", Primitive::Cube.index() as i32);
        set_bool(&mut g, cube, "visible", false);
        let hidden = scene_cube_reference(&g, vdb);
        assert!(hidden.is_none() || hidden.unwrap().name != "Cube1");
    }

    #[test]
    fn cube_reference_falls_back_to_an_unwired_cube() {
        let mut g = Graph::new();
        let cube = add(&mut g, NodeKind::Model3D, "Cube");
        set_int(&mut g, cube, "primitive", Primitive::Cube.index() as i32);
        set(&mut g, cube, "primitive_size", 4.0);
        let vdb = add(&mut g, NodeKind::VdbIn, "Smoke");
        let reference = scene_cube_reference(&g, vdb).expect("project Cube is found");
        assert_eq!(reference.name, "Cube");
        assert!((reference.size - 4.0).abs() < 1e-5, "{}", reference.size);
    }

    #[test]
    fn lights_are_gathered_with_their_type_and_parent_transform() {
        let mut g = Graph::new();
        let scene = add(&mut g, NodeKind::Scene3D, "Scene");
        let rig = add(&mut g, NodeKind::Transform3D, "Rig");
        set(&mut g, rig, "translate_x", 4.0);
        let point = add(&mut g, NodeKind::Light3D, "Key");
        set(&mut g, point, "light_type", 0.0);
        set(&mut g, point, "intensity", 3.0);
        let direct = add(&mut g, NodeKind::Light3D, "Sun");
        set(&mut g, direct, "light_type", 1.0);
        g.node_mut(direct)
            .unwrap()
            .param_mut("color")
            .unwrap()
            .value = Value::Color([1.0, 0.5, 0.25, 1.0]);
        let hub = add(&mut g, NodeKind::Scene3D, "Lights");
        connect(&mut g, point, hub, 1);
        connect(&mut g, direct, hub, 2);
        connect(&mut g, hub, rig, 0);
        connect(&mut g, rig, scene, 0);

        let plan = compile(&g, Some(scene), None);
        assert_eq!(plan.lights.len(), 2);
        let key = plan.lights.iter().find(|l| l.node == point).unwrap();
        assert_eq!(key.kind, LightKind::Point);
        assert!((key.intensity - 3.0).abs() < 1e-4);
        assert!((key.world.0[0][3] - 4.0).abs() < 1e-4, "parent transform is folded in");
        let sun = plan.lights.iter().find(|l| l.node == direct).unwrap();
        assert_eq!(sun.kind, LightKind::Direct);
        assert!((sun.colour[1] - 0.5).abs() < 1e-4);
        assert_eq!(sun.kind.icon(), IconKind::DirectLight);
    }

    #[test]
    fn light_linking_shadow_and_area_knobs_reach_the_compiled_plan() {
        let mut g = Graph::new();
        let light = add(&mut g, NodeKind::Light3D, "Fill");
        set(&mut g, light, "light_type", 3.0);
        set(&mut g, light, "area_width", 4.0);
        set(&mut g, light, "area_height", 2.0);
        set(&mut g, light, "area_samples", 8.0);
        set_bool(&mut g, light, "cast_shadow", true);
        set(&mut g, light, "shadow_softness", 2.5);
        set(&mut g, light, "shadow_bias", 0.05);
        set_bool(&mut g, light, "self_shadow", false);
        set(&mut g, light, "link_mode", 1.0);
        g.node_mut(light).unwrap().param_mut("link_objects").unwrap().value =
            Value::Text("Cube, 42".into());
        let scene = add(&mut g, NodeKind::Scene3D, "Scene");
        connect(&mut g, light, scene, 1);

        let plan = compile(&g, Some(scene), None);
        let compiled = &plan.lights[0];
        assert_eq!(compiled.kind, LightKind::Planar);
        assert!((compiled.area_width - 4.0).abs() < 1e-4);
        assert!((compiled.area_height - 2.0).abs() < 1e-4);
        assert_eq!(compiled.area_samples, 8);
        assert!(compiled.cast_shadow);
        assert!(!compiled.self_shadow);
        assert!((compiled.shadow_softness - 2.5).abs() < 1e-4);
        assert!((compiled.shadow_bias - 0.05).abs() < 1e-4);
        assert_eq!(compiled.link_mode, LightLinkMode::Include);
        assert_eq!(compiled.link_targets, vec!["Cube".to_string(), "42".to_string()]);
    }

    #[test]
    fn cam_socket_selects_the_render_camera_and_transforms_are_compiled_for_gizmos() {
        let mut g = Graph::new();
        let hub = add(&mut g, NodeKind::Scene3D, "Scene");
        let first = add(&mut g, NodeKind::Camera3D, "Wide");
        let chosen = add(&mut g, NodeKind::Camera3D, "Hero");
        let rig = add(&mut g, NodeKind::Transform3D, "Rig");
        set(&mut g, rig, "translate_x", 7.0);
        connect(&mut g, first, hub, 1);
        connect(&mut g, chosen, hub, SCENE_CAM_SLOT);
        connect(&mut g, rig, hub, 2);

        assert_eq!(scene_camera(&g, Some(hub)), Some(chosen));
        let plan = compile(&g, Some(hub), None);
        assert_eq!(
            plan.active_camera(scene_camera(&g, Some(hub))).unwrap().node,
            chosen
        );
        assert_eq!(plan.transforms.len(), 1);
        assert_eq!(plan.transforms[0].node, rig);
        assert!((plan.transforms[0].world.0[0][3] - 7.0).abs() < 1e-4);
    }

    #[test]
    fn cam_inside_a_transform_still_selects_that_camera() {
        let mut g = Graph::new();
        let hub = add(&mut g, NodeKind::Scene3D, "Scene");
        let other = add(&mut g, NodeKind::Camera3D, "Wide");
        let rig = add(&mut g, NodeKind::Transform3D, "Camera Rig");
        let hero = add(&mut g, NodeKind::Camera3D, "Hero");
        set(&mut g, rig, "translate_z", -2.0);
        connect(&mut g, other, hub, 1);
        connect(&mut g, rig, hub, SCENE_CAM_SLOT);
        connect(&mut g, hero, rig, 0);

        assert_eq!(scene_camera(&g, Some(hub)), Some(hero));
        let plan = compile(&g, Some(hub), None);
        let active = plan.active_camera(scene_camera(&g, Some(hub))).unwrap();
        assert_eq!(active.node, hero);
        // Resolving the right camera is not enough: its rig must actually move
        // the lens, otherwise the render ignores the Transform 3D.
        let eye = active.camera.position();
        assert!((eye.z + 2.0).abs() < 1e-5, "rig should move the camera: {eye:?}");
    }

    #[test]
    fn project_ratio_and_subdivisions_reach_the_compiled_card() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Ratio Card");
        set(&mut g, card, "height", 2.0);
        // Width is deliberately wrong: Project Ratio must win when enabled.
        set(&mut g, card, "width", 99.0);

        let plan = compile_with_aspect(&g, Some(card), None, Some(16.0 / 9.0));
        let c = &plan.cards[0];
        let corner = c.world.transform_point(Vec3::new(0.5, 0.0, 0.0));
        assert!((corner.x - 16.0 / 9.0).abs() < 1e-5, "{corner:?}");
        assert_eq!(c.subdiv_x, 10);
        assert_eq!(c.subdiv_y, 10);
        assert!(!c.bend.is_active(), "a new card must stay flat");
        assert_eq!(c.bend.axis, BendAxis::X);

        // With the aspect omitted, unit tests and legacy callers keep the
        // explicit Width knob rather than silently changing old scenes.
        let legacy = compile(&g, Some(card), None);
        let corner = legacy.cards[0].world.transform_point(Vec3::new(0.5, 0.0, 0.0));
        assert!((corner.x - 99.0 * 0.5).abs() < 1e-5);
    }

    #[test]
    fn card_scale_z_reaches_the_compiled_world_matrix() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Depth Card");
        set(&mut g, card, "scale_z", 2.5);
        let plan = compile(&g, Some(card), None);
        let depth = plan.cards[0]
            .world
            .transform_vector(Vec3::Z)
            .length();
        assert!((depth - 2.5).abs() < 1e-5, "depth scale must reach the card");
    }

    #[test]
    fn bend_knobs_reach_the_compiled_control_mesh() {
        let mut g = Graph::new();
        let card = add(&mut g, NodeKind::Card3D, "Bent Card");
        set(&mut g, card, "width", 4.0);
        set(&mut g, card, "height", 2.0);
        set(&mut g, card, "bend_angle", 90.0);
        set(&mut g, card, "bend_axis", 1.0);
        set(&mut g, card, "bend_origin", 0.5);

        let plan = compile(&g, Some(card), None);
        let c = &plan.cards[0];
        assert_eq!(c.bend.axis, BendAxis::Y);
        assert!((c.bend.span - 4.0).abs() < 1e-5, "{:?}", c.bend);
        assert!((c.bend.origin - 0.5).abs() < 1e-5);
        let edge = c.bend.deform(Vec3::new(0.5, 0.0, 0.0));
        assert!(edge.z > 0.0 && edge.x > 0.0, "{edge:?}");
    }

    #[test]
    fn a_material_node_overrides_the_glb_material() {
        let mut g = Graph::new();
        let material = add(&mut g, NodeKind::Material3D, "Blue Metal");
        if let Some(n) = g.node_mut(material) {
            for p in &mut n.params {
                match p.key.as_str() {
                    "base_color" => p.value = Value::Color([0.1, 0.3, 0.8, 1.0]),
                    "metallic" => p.value = Value::Float(0.9),
                    "roughness" => p.value = Value::Float(0.2),
                    "reflection" => p.value = Value::Float(0.25),
                    _ => {}
                }
            }
        }
        set(&mut g, material, "displacement_scale", 0.35);
        set(&mut g, material, "displacement_midlevel", 0.4);
        set(&mut g, material, "displacement_direction", 3.0);
        let height = add(&mut g, NodeKind::Background, "Height Plate");
        connect(&mut g, height, material, 0);
        let model = add(&mut g, NodeKind::Model3D, "Cube");
        if let Some(n) = g.node_mut(model) {
            let path = n.params.iter_mut().find(|p| p.key == "model_path").unwrap();
            path.value = Value::Text("Comps/SampleCube.glb".into());
        }
        connect(&mut g, material, model, MODEL_MATERIAL_SLOT);

        let plan = compile(&g, Some(model), None);
        assert_eq!(plan.models.len(), 1);
        assert_eq!(plan.models[0].sources.height, Some(height));
        assert_eq!(plan.models[0].sources.color, None);
        let override_mat = plan.models[0].material.as_ref().expect("material override");
        assert!((override_mat.base_color[2] - 0.8).abs() < 1e-5);
        assert!((override_mat.metallic - 0.9).abs() < 1e-5);
        assert!((override_mat.roughness - 0.2).abs() < 1e-5);
        assert!((override_mat.reflection - 0.25).abs() < 1e-5);
        assert_eq!(override_mat.name, "Blue Metal");
        let disp = override_mat.displacement.as_ref().expect("displacement settings");
        assert!((disp.scale - 0.35).abs() < 1e-5);
        assert!((disp.midlevel - 0.4).abs() < 1e-5);
        assert_eq!(disp.direction, DisplacementDirection::Z);
        assert!(disp.height_texture.is_none(), "image resolution belongs to the renderer");
    }

    #[test]
    fn model3d_primitives_compile_without_a_model_file() {
        for (index, triangles) in [(1, 2), (2, 12), (3, 16 * 8 * 2)] {
            let mut g = Graph::new();
            let node = add(&mut g, NodeKind::Model3D, "Primitive");
            set_int(&mut g, node, "primitive", index);
            set_int(&mut g, node, "primitive_detail", if index == 3 { 16 } else { 1 });
            set(&mut g, node, "primitive_size", 3.0);
            let plan = compile(&g, Some(node), None);
            assert_eq!(plan.models.len(), 1, "primitive index {index}");
            assert!(
                plan.warnings.iter().all(|w| !w.contains("no model file")),
                "a primitive should not ask for a file: {:?}",
                plan.warnings
            );
            let model = &plan.models[0].model;
            assert_eq!(model.parts.len(), 1);
            let mesh = &model.parts[0].mesh;
            assert_eq!(mesh.triangle_count(), triangles);
            let (min, max) = mesh.bounds().unwrap();
            assert!((max.x - min.x - 3.0).abs() < 1.0e-3, "{index}: {min:?} {max:?}");
        }
    }

    #[test]
    fn model3d_still_requires_a_file_in_file_mode() {
        let mut g = Graph::new();
        let node = add(&mut g, NodeKind::Model3D, "Empty");
        let plan = compile(&g, Some(node), None);
        assert!(plan.models.is_empty());
        assert!(plan.warnings.iter().any(|w| w.contains("no model file")));
    }

    #[test]
    fn legacy_material_without_reflection_param_keeps_full_reflection() {
        let mut g = Graph::new();
        let material = add(&mut g, NodeKind::Material3D, "Legacy");
        if let Some(n) = g.node_mut(material) {
            n.params.retain(|param| param.key != "reflection");
        }
        let mat = material_from_node(g.node(material).unwrap());
        assert_eq!(mat.reflection, 1.0);
    }

    #[test]
    fn wired_material_channels_replace_their_sliders() {
        let mut g = Graph::new();
        let material = add(&mut g, NodeKind::Material3D, "Textured");
        if let Some(n) = g.node_mut(material) {
            for p in &mut n.params {
                match p.key.as_str() {
                    "base_color" => p.value = Value::Color([0.1, 0.3, 0.8, 1.0]),
                    "metallic" => p.value = Value::Float(0.25),
                    "roughness" => p.value = Value::Float(0.75),
                    _ => {}
                }
            }
        }
        // Every channel starts unconnected: the sliders are what shades.
        let plain = material_from_node(g.node(material).unwrap());
        assert_eq!(plain.base_color, [0.1, 0.3, 0.8, 1.0]);
        assert!((plain.metallic - 0.25).abs() < 1e-5);
        assert!((plain.roughness - 0.75).abs() < 1e-5);

        let mut plates = Vec::new();
        for (slot, label) in [
            (MATERIAL_COLOR_SLOT, "Color"),
            (MATERIAL_METAL_SLOT, "Metal"),
            (MATERIAL_ROUGH_SLOT, "Rough"),
            (MATERIAL_CUTOFF_SLOT, "Cutoff"),
        ] {
            let plate = add(&mut g, NodeKind::Background, label);
            connect(&mut g, plate, material, slot);
            plates.push(plate);
        }
        let sources = MaterialSources::from_material(g.node(material).unwrap());
        assert_eq!(sources.color, Some(plates[0]));
        assert_eq!(sources.metal, Some(plates[1]));
        assert_eq!(sources.rough, Some(plates[2]));
        assert_eq!(sources.cutoff, Some(plates[3]));
        assert!(sources.height.is_none());
        assert_eq!(sources.all().count(), 4);

        // A wired COLOR plate owns the albedo, so the picker is neutralised to
        // white. METAL and ROUGH keep their authored scalar: the samplers
        // ignore it as soon as a plate is present.
        let wired = material_from_node(g.node(material).unwrap());
        assert_eq!(wired.base_color, [1.0, 1.0, 1.0, 1.0]);
        assert!((wired.metallic - 0.25).abs() < 1e-5);
        assert!((wired.roughness - 0.75).abs() < 1e-5);
    }

    #[test]
    fn text3d_compiles_into_a_mesh() {
        let mut g = Graph::new();
        let text = add(&mut g, NodeKind::Text3D, "Title");
        if let Some(n) = g.node_mut(text) {
            let body = n.params.iter_mut().find(|p| p.key == "body").unwrap();
            body.value = Value::Text("NODA".into());
        }
        let plan = compile(&g, Some(text), None);
        assert!(plan.cards.is_empty(), "the mesh path must not emit plates");
        assert_eq!(plan.texts.len(), 1);
        let compiled = &plan.texts[0];
        assert_eq!(compiled.node, text);
        assert_eq!(compiled.name, "Title");
        assert!(compiled.mesh.triangle_count() > 0, "glyphs must mesh");
        assert_eq!(compiled.material.base_color, [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn particle3d_compiles_as_an_emitter() {
        if !NodeKind::Particle3D.is_creatable() { return; } // gated in Master
        let mut g = Graph::new();
        let emitter = add(&mut g, NodeKind::Particle3D, "Spray");
        set(&mut g, emitter, "birth_rate", 90.0);
        let plan = compile(&g, Some(emitter), None);
        assert_eq!(plan.emitters.len(), 1);
        assert_eq!(plan.emitters[0].config.spawn_rate(), 90.0);
        assert_eq!(plan.emitters[0].config.shape(), 1, "particles default to a sphere emitter");
        assert!(plan.emitters[0].face_camera, "sprites face the camera by default");
        assert!(
            !plan.emitters[0].config.random_rotation(),
            "sprites start upright unless Random Rotation is enabled"
        );
        assert!(plan.emitters[0].blend_additive, "particles add light by default");
        assert_eq!(plan.emitters[0].simulation_start, 0);
        assert_eq!(plan.emitters[0].motion_blur, 0.0);
        assert!(plan.cards.is_empty());

        let mut flat = Graph::new();
        let flat_emitter = add(&mut flat, NodeKind::Particle3D, "Sheet");
        flat.node_mut(flat_emitter).unwrap().set_f("face_camera", 0.0);
        flat.node_mut(flat_emitter).unwrap().set_f("random_rotation", 1.0);
        flat.node_mut(flat_emitter).unwrap().set_f("simulation_start", 150.0);
        let flat_plan = compile(&flat, Some(flat_emitter), None);
        assert!(!flat_plan.emitters[0].face_camera);
        assert!(flat_plan.emitters[0].config.random_rotation());
        assert_eq!(flat_plan.emitters[0].simulation_start, 150);
        flat.node_mut(flat_emitter).unwrap().set_f("motion_blur", 0.35);
        flat.node_mut(flat_emitter).unwrap().set_f("blend", 1.0);
        let flat_plan = compile(&flat, Some(flat_emitter), None);
        assert_eq!(flat_plan.emitters[0].motion_blur, 0.35);
        assert!(!flat_plan.emitters[0].blend_additive, "Over must remain selectable");
    }

    #[test]
    fn vdbin_compiles_as_a_scene_volume() {
        if !NodeKind::VdbIn.is_creatable() { return; } // gated in Master
        let mut g = Graph::new();
        let volume = add(&mut g, NodeKind::VdbIn, "Smoke");
        g.node_mut(volume).unwrap().param_mut("path").unwrap().value =
            Value::Text("smoke_####.vdb".into());
        g.node_mut(volume).unwrap().param_mut("grids").unwrap().value =
            Value::Text("density, temperature".into());
        let plan = compile(&g, Some(volume), None);
        assert_eq!(plan.volumes.len(), 1);
        let compiled = &plan.volumes[0];
        assert_eq!(compiled.node, volume);
        assert_eq!(compiled.name, "Smoke");
        assert_eq!(compiled.path, "smoke_####.vdb");
        assert!(compiled.sequence);
        assert_eq!(compiled.grids, "density, temperature");
        assert_eq!(compiled.density_grid, "density");
        assert_eq!(compiled.emission_grid, "flames");
        assert_eq!(compiled.steps, 96);
        assert_eq!(compiled.cache_frames, 3);
        assert_eq!(compiled.coordinate_system, 0);
        assert_eq!(compiled.parent, Mat4::rotation_x(-90.0));
        assert!(plan.cards.is_empty());
    }

    #[test]
    fn vdbin_y_up_keeps_the_parent_unrotated() {
        if !NodeKind::VdbIn.is_creatable() { return; } // gated in Master
        let mut g = Graph::new();
        let volume = add(&mut g, NodeKind::VdbIn, "Smoke");
        g.node_mut(volume).unwrap().param_mut("coordinate_system").unwrap().value =
            Value::Int(1);
        let plan = compile(&g, Some(volume), None);
        assert_eq!(plan.volumes[0].parent, Mat4::IDENTITY);
    }

    #[test]
    fn vdbin_scale_and_translation_reach_the_compiled_parent() {
        if !NodeKind::VdbIn.is_creatable() { return; } // gated in Master
        let mut g = Graph::new();
        let volume = add(&mut g, NodeKind::VdbIn, "Smoke");
        set(&mut g, volume, "translate_x", 10.0);
        set(&mut g, volume, "translate_y", -2.0);
        set(&mut g, volume, "translate_z", 3.0);
        set(&mut g, volume, "scale", 0.1);

        let plan = compile(&g, Some(volume), None);
        let expected = Mat4::translation(Vec3::new(10.0, -2.0, 3.0))
            * Mat4::scaling(Vec3::new(0.1, 0.1, 0.1))
            * Mat4::rotation_x(-90.0);
        assert_eq!(plan.volumes[0].parent, expected);

        // A local Z-up point must shrink, rotate to Y-up, then translate.
        let point = plan.volumes[0].parent.transform_point(Vec3::new(0.0, 0.0, 1.0));
        assert!((point.x - 10.0).abs() < 1e-5, "x={}", point.x);
        assert!((point.y + 1.9).abs() < 1e-5, "y={}", point.y);
        assert!((point.z - 3.0).abs() < 1e-5, "z={}", point.z);
    }

    #[cfg(feature = "vdb-preview")]
    #[test]
    fn fitted_vdb_pivot_stays_fixed_when_frame_bounds_grow() {
        let mut g = Graph::new();
        let id = add(&mut g, NodeKind::VdbIn, "Smoke");
        set(&mut g, id, "scale", 0.2);
        set(&mut g, id, "vdb_pivot_x", 12.0);
        set(&mut g, id, "vdb_pivot_y", 5.0);
        set(&mut g, id, "vdb_pivot_z", -2.0);
        let grid = super::super::volume::VolumeTransform { translation: [3.0, -1.0, 2.0], voxel_size: [1.0; 3] };
        let bounds_a = ([1, 2, 3], [8, 9, 10]);
        let bounds_b = ([-9, 2, 3], [25, 11, 13]);
        let shot = |g: &Graph| compile(g, Some(id), None).volumes.remove(0);
        let pose = |v: &CompiledVolume, (min,max)| v.placement_transform(&grid, min, max);
        let legacy = shot(&g);
        assert_ne!(pose(&legacy, bounds_a), pose(&legacy, bounds_b));
        g.node_mut(id).unwrap().param_mut("vdb_placement").unwrap().value = Value::Enum(2);
        let fitted = shot(&g);
        assert_eq!(pose(&fitted, bounds_a), pose(&fitted, bounds_b));
        assert!((crate::engine::volume_shading(&fitted).optical_distance_scale - 5.0).abs() < 1e-6);
        g.node_mut(id).unwrap().param_mut("vdb_placement").unwrap().value = Value::Enum(1);
        let source = shot(&g);
        assert_eq!(pose(&source,bounds_a), source.parent);
        assert_eq!(pose(&source,bounds_b), source.parent);
    }

    #[test]
    fn vdbin_colours_drive_the_volume_shading() {
        if !NodeKind::VdbIn.is_creatable() { return; } // gated in Master
        let mut g = Graph::new();
        let volume = add(&mut g, NodeKind::VdbIn, "Smoke");
        let node = g.node_mut(volume).unwrap();
        node.param_mut("smoke_color").unwrap().value = Value::Color([0.02, 0.03, 0.04, 1.0]);
        node.param_mut("fire_color").unwrap().value = Value::Color([1.0, 0.25, 0.05, 1.0]);
        node.param_mut("fire_intensity").unwrap().value = Value::Float(2.5);
        node.param_mut("vdb_solo").unwrap().value = Value::Enum(2);
        node.param_mut("vdb_lighting").unwrap().value = Value::Float(0.5);
        node.param_mut("vdb_self_shadow").unwrap().value = Value::Float(0.25);
        node.param_mut("vdb_anisotropy").unwrap().value = Value::Float(0.4);
        node.param_mut("vdb_multi_scatter").unwrap().value = Value::Float(0.6);
        node.param_mut("vdb_vector_grid").unwrap().value = Value::Text("velocity".into());
        node.param_mut("vdb_velocity_streaks").unwrap().value = Value::Float(0.75);
        let plan = compile(&g, Some(volume), None);
        assert_eq!(plan.volumes[0].smoke, [0.02, 0.03, 0.04]);
        assert_eq!(plan.volumes[0].fire, [1.0, 0.25, 0.05]);
        assert_eq!(plan.volumes[0].fire_intensity, 2.5);
        assert_eq!(plan.volumes[0].solo, 2);
        assert_eq!(plan.volumes[0].lighting, 0.5);
        assert_eq!(plan.volumes[0].self_shadow, 0.25);
        assert_eq!(plan.volumes[0].anisotropy, 0.4);
        assert_eq!(plan.volumes[0].multi_scatter, 0.6);
        assert_eq!(plan.volumes[0].vector_grid, "velocity");
        assert_eq!(plan.volumes[0].velocity_streaks, 0.75);
        let shading = crate::engine::volume_shading(&plan.volumes[0]);
        assert_eq!(shading.lighting, 0.5);
        assert_eq!(shading.self_shadow, 0.25);
        assert_eq!(shading.anisotropy, 0.4);
        assert_eq!(shading.multi_scatter, 0.6);
        assert_eq!(shading.vector_grid, "velocity");
        assert_eq!(shading.velocity_streaks, 0.75);
    }

    #[test]
    fn text3d_material_socket_drives_the_look() {
        let mut g = Graph::new();
        let text = add(&mut g, NodeKind::Text3D, "Title");
        let plate = add(&mut g, NodeKind::Checkerboard, "Grain");
        let material = add(&mut g, NodeKind::Material3D, "Brushed");
        connect(&mut g, plate, material, MATERIAL_COLOR_SLOT);
        connect(&mut g, material, text, TEXT_MATERIAL_SLOT);
        set(&mut g, material, "metallic", 0.8);
        set(&mut g, text, "opacity", 0.5);

        let plan = compile(&g, Some(text), None);
        let compiled = &plan.texts[0];
        assert_eq!(compiled.sources.color, Some(plate), "COLOR plate must be carried");
        assert!((compiled.material.metallic - 0.8).abs() < 1e-5);
        assert!(
            (compiled.material.base_color[3] - 0.5).abs() < 1e-5,
            "Opacity stays a node control"
        );
        assert!(compiled.lit, "a wired material is shaded as a PBR surface");
        // A wired COLOR plate owns the albedo, so the picker is neutralised.
        assert_eq!(compiled.material.base_color, [1.0, 1.0, 1.0, 0.5]);
    }

    #[test]
    fn text3d_legacy_geometry_warns_that_its_material_is_ignored() {
        let mut g = Graph::new();
        let text = add(&mut g, NodeKind::Text3D, "Title");
        let material = add(&mut g, NodeKind::Material3D, "Brushed");
        connect(&mut g, material, text, TEXT_MATERIAL_SLOT);
        if let Some(n) = g.node_mut(text) {
            n.params.iter_mut().find(|p| p.key == "geometry").unwrap().value =
                Value::Enum(TEXT_GEOMETRY_LEGACY);
        }
        let plan = compile(&g, Some(text), None);
        assert!(plan.texts.is_empty());
        assert!(
            plan.warnings.iter().any(|w| w.contains("Geometry is Legacy")),
            "a material on a plate text must not be silently ignored: {:?}",
            plan.warnings
        );
    }

    #[test]
    fn text3d_unlit_emits_the_authored_colour() {
        // Unlit is the default so a title reaches the image exactly as typed,
        // even with no 3D Light in the scene. Lit hands it to the PBR path.
        let mut g = Graph::new();
        let text = add(&mut g, NodeKind::Text3D, "Title");
        if let Some(n) = g.node_mut(text) {
            n.params.iter_mut().find(|p| p.key == "color").unwrap().value =
                Value::Color([1.0, 0.9, 0.2, 1.0]);
        }
        let plan = compile(&g, Some(text), None);
        let compiled = &plan.texts[0];
        assert!(!compiled.lit, "3D Text defaults to Unlit");
        assert_eq!(compiled.material.emissive, [1.0, 0.9, 0.2]);
        assert_eq!(compiled.material.base_color, [1.0, 0.9, 0.2, 1.0]);

        if let Some(n) = g.node_mut(text) {
            n.params.iter_mut().find(|p| p.key == "shading").unwrap().value =
                Value::Enum(TEXT_SHADING_LIT);
        }
        let plan = compile(&g, Some(text), None);
        let compiled = &plan.texts[0];
        assert!(compiled.lit);
        assert!(compiled.material.emissive[0] < 0.3, "Lit keeps a small floor");
    }

    #[test]
    fn text3d_mesh_extrusion_thickens_the_mesh() {
        let mut g = Graph::new();
        let text = add(&mut g, NodeKind::Text3D, "Extruded");
        let plan = compile(&g, Some(text), None);
        let flat = plan.texts[0].mesh.bounds().expect("flat bounds");
        assert!((flat.1.z - flat.0.z).abs() < 1.0e-5, "no extrude, no depth");

        set(&mut g, text, "extrude", 0.2);
        let plan = compile(&g, Some(text), None);
        let thick = plan.texts[0].mesh.bounds().expect("thick bounds");
        assert!(thick.0.z < -0.19, "extrude pushes the back cap: {thick:?}");
    }

    #[test]
    fn text3d_legacy_geometry_keeps_the_plate_stack() {
        let mut g = Graph::new();
        let text = add(&mut g, NodeKind::Text3D, "Extruded");
        if let Some(n) = g.node_mut(text) {
            n.params.iter_mut().find(|p| p.key == "geometry").unwrap().value =
                Value::Enum(TEXT_GEOMETRY_LEGACY);
            n.params.iter_mut().find(|p| p.key == "body").unwrap().value =
                Value::Text("NODA".into());
        }
        set(&mut g, text, "extrude", 0.2);
        let plan = compile(&g, Some(text), None);
        assert!(plan.texts.is_empty(), "Legacy must not build a mesh");
        assert!(plan.cards.len() > 1, "extrude must create layer copies");
        assert!(plan.cards[0].tint[0] > plan.cards.last().unwrap().tint[0]);
        let front = plan.cards[0].world.transform_point(Vec3::ZERO);
        let back = plan.cards.last().unwrap().world.transform_point(Vec3::ZERO);
        assert!(back.z < front.z, "later layers sit behind the front face");
        // The plates still rasterise through the historical text renderer.
        let style = plan.cards[0].text.as_ref().expect("text style");
        let img = text_image(style);
        assert!(img.px.iter().any(|p| p[3] > 0.01), "glyphs must rasterise");
    }

    #[test]
    fn spot_knobs_reach_the_compiled_plan() {
        let mut g = Graph::new();
        let light = add(&mut g, NodeKind::Light3D, "Spot Key");
        set(&mut g, light, "light_type", 4.0);
        set(&mut g, light, "spot_angle", 50.0);
        set(&mut g, light, "spot_penumbra", 0.4);
        let scene = add(&mut g, NodeKind::Scene3D, "Scene");
        connect(&mut g, light, scene, 1);

        let plan = compile(&g, Some(scene), None);
        let compiled = &plan.lights[0];
        assert_eq!(compiled.kind, LightKind::Spot);
        assert_eq!(compiled.kind.name(), "Spot");
        assert_eq!(compiled.kind.icon(), IconKind::SpotLight);
        assert!((compiled.spot_angle - 50.0).abs() < 1e-4);
        assert!((compiled.spot_penumbra - 0.4).abs() < 1e-4);
    }

    #[test]
    fn spot_cones_are_shared_by_both_renderers() {
        let (outer, inner) = spot_cosines(40.0, 0.25);
        assert!(inner > outer, "the inner cone must be narrower");
        assert!((spot_weight(1.0, outer, inner) - 1.0).abs() < 1e-6);
        assert!((spot_weight(0.0, outer, inner)).abs() < 1e-6);
        let mid = spot_weight((outer + inner) * 0.5, outer, inner);
        assert!(mid > 0.0 && mid < 1.0, "the penumbra must be fractional: {mid}");

        let (outer, inner) = spot_cosines(30.0, 0.0);
        assert!(inner >= outer);
        assert_eq!(spot_weight(1.0, outer, inner), 1.0);
        assert_eq!(spot_weight(0.0, outer, inner), 0.0);
    }

    #[test]
    fn hdri_knobs_reach_the_compiled_plan() {
        let mut g = Graph::new();
        let light = add(&mut g, NodeKind::Light3D, "Environment");
        set(&mut g, light, "light_type", 5.0);
        set(&mut g, light, "intensity", 2.5);
        set(&mut g, light, "hdri_rotation", 90.0);
        set_int(&mut g, light, "hdri_samples", 16);
        set(&mut g, light, "hdri_specular", 1.8);
        set(&mut g, light, "hdri_ao_strength", 0.75);
        set_int(&mut g, light, "hdri_ao_samples", 6);
        set(&mut g, light, "hdri_ao_radius", 4.0);
        let path = format!(
            "{}/tests/fixtures/hdri/studio_blue_warm.exr",
            env!("CARGO_MANIFEST_DIR")
        );
        set_text(&mut g, light, "hdri_path", &path);

        let plan = compile(&g, Some(light), None);
        let compiled = &plan.lights[0];
        assert_eq!(compiled.kind, LightKind::Hdri);
        assert_eq!(compiled.kind.name(), "HDRI");
        assert_eq!(compiled.kind.icon(), IconKind::AmbientLight);
        assert_eq!(compiled.hdri_path, path);
        assert!((compiled.hdri_rotation - 90.0).abs() < 1e-4);
        assert_eq!(compiled.hdri_samples, 16);
        assert!((compiled.hdri_specular - 1.8).abs() < 1e-4);
        assert!((compiled.hdri_ao_strength - 0.75).abs() < 1e-4);
        assert_eq!(compiled.hdri_ao_samples, 6);
        assert!((compiled.hdri_ao_radius - 4.0).abs() < 1e-4);
        assert!((compiled.intensity - 2.5).abs() < 1e-4);
        let map = compiled.hdri_map.as_ref().expect("fixture must load");
        assert_eq!((map.width(), map.height()), (128, 64));
    }

    #[test]
    fn hdri_without_a_file_warns_instead_of_panicking() {
        let mut g = Graph::new();
        let light = add(&mut g, NodeKind::Light3D, "Empty Environment");
        set(&mut g, light, "light_type", 5.0);
        let plan = compile(&g, Some(light), None);
        assert_eq!(plan.lights[0].kind, LightKind::Hdri);
        assert!(plan.lights[0].hdri_map.is_none());
        assert!(plan.warnings.iter().any(|w| w.contains("no HDRI file")));
    }
}
