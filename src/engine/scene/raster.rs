//! A CPU scanline rasteriser for textured 3D cards.
//!
//! The pipeline is the classic software one, in the order that makes each stage
//! testable on its own:
//!
//! 1. **Card space.** A card is a unit quad in its local XY plane, facing `+Z`,
//!    spanning `[-0.5, 0.5]` in both axes, with `(0, 0)` UV at the bottom-left.
//!    The node's transform scales and places it, so a `Card3D` with scale `(2, 1)`
//!    is a 2×1 rectangle.
//! 2. **Backface culling** in world space, from the card normal against the
//!    direction to the eye.
//! 3. **Painter's order.** Cards are sorted back-to-front by their centroid
//!    depth. A depth test alone cannot composite transparency correctly, because
//!    a near transparent card would reject the opaque card behind it. Sorting
//!    fixes the blend order; the depth test then only catches genuinely
//!    mis-ordered geometry.
//! 4. **Near-plane clipping** in view space, against `z = -near`. Clipping before
//!    the perspective divide is what keeps a card that straddles the eye from
//!    producing an inverted, wrapped image.
//! 5. **Projection** to pixel space, carrying `1/w` so attributes can be
//!    interpolated perspective-correctly.
//! 6. **Scanline fill** with edge functions, a depth test on `z_ndc`, bilinear
//!    texture sampling and a premultiplied `over` blend.
//! 7. **Supersampling.** The whole image is rendered at `samples`× resolution and
//!    box-filtered down, which is what gives card edges and textures their
//!    anti-aliasing.
//!
//! All colours are scene-linear premultiplied RGBA, matching
//! [`Image`](crate::engine::Image). The rasteriser never applies a display
//! transform: its output is scene-linear and goes through the same OpenColorIO
//! chain as any other node's.

use std::sync::Arc;

use rayon::prelude::*;

use super::bend::Bend;
use super::camera::{Camera, Projection};
use super::compile::{spot_cosines, spot_weight, CompiledLight, LightKind, LightLinkMode};
use super::material::{
    environment_diffuse, environment_specular, shade_at as shade_pbr_at, PbrMaterial,
};
use super::math::{Mat4, Vec3, Vec4};
use super::mesh::Mesh;
use crate::engine::Image;
use crate::model::NodeId;

/// One textured quad, ready to rasterise.
#[derive(Clone)]
pub struct CardInstance {
    /// Object-to-world transform for the unit quad.
    pub world: Mat4,
    /// Premultiplied linear RGBA texture. `None` draws a flat white card, which
    /// is what an unconnected `Card3D` should look like in the viewport.
    pub texture: Option<Arc<Image>>,
    /// Multiplied into all four channels, because the colour is premultiplied.
    pub opacity: f32,
    /// Linear RGB tint. Extruded 3D Text layers darken this for depth.
    pub tint: [f32; 3],
    /// Draw both faces instead of culling the back one.
    pub double_sided: bool,
    /// Add light instead of alpha-over compositing. Emissive particles use
    /// this so their translucent edges cannot darken brighter sprites behind
    /// them; solid cards keep the default `false`.
    pub additive: bool,
    /// Let this card write the depth buffer. Alpha-blended particles set this
    /// to `false`: their stretched, mostly transparent quads would otherwise
    /// punch fixed-depth holes in later sprites.
    pub depth_write: bool,
    /// Control-mesh density used when Bend is active.
    pub subdiv_x: usize,
    pub subdiv_y: usize,
    /// Signed Bend in card-local space. `Bend::OFF` keeps the single-quad path.
    pub bend: Bend,
}

impl CardInstance {
    /// An untextured white card at `world`.
    pub fn plain(world: Mat4) -> CardInstance {
        CardInstance {
            world,
            texture: None,
            opacity: 1.0,
            tint: [1.0, 1.0, 1.0],
            double_sided: false,
            additive: false,
            depth_write: true,
            subdiv_x: 1,
            subdiv_y: 1,
            bend: Bend::OFF,
        }
    }

    /// A textured card at `world`.
    pub fn textured(world: Mat4, texture: Arc<Image>) -> CardInstance {
        CardInstance {
            world,
            texture: Some(texture),
            opacity: 1.0,
            tint: [1.0, 1.0, 1.0],
            double_sided: false,
            additive: false,
            depth_write: true,
            subdiv_x: 1,
            subdiv_y: 1,
            bend: Bend::OFF,
        }
    }
}

/// Output size, background and anti-aliasing for one render.
#[derive(Clone, Copy, Debug)]
pub struct RasterSettings {
    pub width: usize,
    pub height: usize,
    /// Premultiplied linear RGBA behind the scene. Transparent by default so a
    /// 3D render can be merged over a 2D plate.
    pub background: [f32; 4],
    /// Supersampling factor per axis: `1` none, `2` 2×2, up to `8` 8×8.
    pub samples: u32,
}

impl Default for RasterSettings {
    fn default() -> RasterSettings {
        RasterSettings { width: 1920, height: 1080, background: [0.0; 4], samples: 2 }
    }
}

/// One imported GLB mesh, ready to rasterise with its PBR material.
#[derive(Clone)]
pub struct MeshInstance {
    pub world: Mat4,
    pub mesh: Arc<Mesh>,
    pub material: PbrMaterial,
    /// Source node, used by light linking and to avoid self-shadow artefacts.
    pub node: NodeId,
    /// Source node name, accepted as a light-linking target.
    pub name: String,
}

/// A camera-like projector carrying one plate through the scene.
///
/// The lens is the same model as `Camera3D`, with any `Transform3D` parent
/// already folded into `camera.parent`. At render time every world-space
/// surface point is projected through this lens, and the plate is composited
/// over that surface with `opacity`. This is the Fusion/Nuke camera-projection
/// model: the projector is an object in the same 3D graph, not a separate 2D
/// warp applied to the finished image.
#[derive(Clone)]
pub struct ProjectorInstance {
    pub camera: Camera,
    pub texture: Option<Arc<Image>>,
    pub opacity: f32,
}

impl ProjectorInstance {
    pub fn new(camera: Camera, texture: Option<Arc<Image>>, opacity: f32) -> Self {
        Self { camera, texture, opacity: opacity.clamp(0.0, 1.0) }
    }
}

/// World-space triangles from one mesh. They are the shadow casters for the
/// deterministic ray shadows; the mesh that receives the shading skips its own
/// triangles, which avoids self-intersection bias artefacts.
#[derive(Clone)]
pub(crate) struct Occluder {
    pub(crate) node: NodeId,
    pub(crate) triangles: Vec<[Vec3; 3]>,
}

pub(crate) fn build_occluder(instance: &MeshInstance) -> Occluder {
    let mut triangles = Vec::new();
    let normal_m = instance
        .world
        .try_inverse()
        .map(|m| m.transpose())
        .unwrap_or(Mat4::IDENTITY);
    for tri in instance.mesh.indices.chunks_exact(3) {
        let mut world = [Vec3::ZERO; 3];
        let mut valid = true;
        for k in 0..3 {
            let Some(v) = instance.mesh.vertices.get(tri[k] as usize) else {
                valid = false;
                break;
            };
            let transformed = normal_m.transform_vector(v.normal);
            let normal = if transformed.length() > 1.0e-8 {
                transformed.normalized()
            } else {
                Vec3::Z
            };
            let mut p = instance.world.transform_point(v.position);
            if let Some(disp) = instance.material.displacement.as_ref() {
                p = disp.displace_world(p, normal, v.uv, &instance.world);
            }
            world[k] = p;
        }
        if valid {
            triangles.push(world);
        }
    }
    Occluder { node: instance.node, triangles }
}

/// Build the world-space triangle occluders used by every shadow-capable
/// backend. Both the CPU rasteriser and the GPU renderer consume the same
/// list, so displacement and transforms cannot drift between them.
pub(crate) fn build_occluders(meshes: &[MeshInstance]) -> Vec<Occluder> {
    meshes.iter().map(build_occluder).collect()
}

/// Rasterise `cards` as seen by `camera` into a new image.
pub fn rasterise(camera: &Camera, cards: &[CardInstance], settings: &RasterSettings) -> Image {
    rasterise_scene(camera, cards, &[], &[], settings)
}

/// Rasterise plane cards and lit meshes together.
///
/// Meshes are drawn first so the depth buffer protects them; cards then blend
/// back-to-front over them, which is the order a compositor expects from a
/// plate. Lights are applied per pixel through the metallic/roughness BRDF.
pub fn rasterise_scene(
    camera: &Camera,
    cards: &[CardInstance],
    meshes: &[MeshInstance],
    lights: &[CompiledLight],
    settings: &RasterSettings,
) -> Image {
    rasterise_projected(camera, cards, meshes, lights, &[], settings)
}

/// Rasterise the scene with camera projection plates applied to every surface.
///
/// The public `rasterise_scene` keeps its original signature so every existing
/// caller and regression test stays unchanged; this is the projector-aware
/// entry point used by `ScanlineRender`.
pub fn rasterise_projected(
    camera: &Camera,
    cards: &[CardInstance],
    meshes: &[MeshInstance],
    lights: &[CompiledLight],
    projectors: &[ProjectorInstance],
    settings: &RasterSettings,
) -> Image {
    rasterise_projected_with_depth(camera, cards, meshes, lights, projectors, settings).0
}

/// One volume's world-to-grid mapping, used to sort translucent cards against
/// the volume's front surface so particles in front of smoke draw over it and
/// particles behind it are attenuated by the volume composite.
#[derive(Clone, Copy, Debug)]
pub struct VolumeFront {
    pub parent: Mat4,
    pub translation: [f64; 3],
    pub voxel_size: [f64; 3],
    /// Sampling box in grid-index coordinates.
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}

impl VolumeFront {
    /// World distance from `eye` along the unit world direction `dir` to the
    /// point where the ray enters the volume's sampling box, or `INFINITY`
    /// when the ray misses it (or the volume is degenerate).
    pub fn entry_distance(&self, eye: Vec3, dir: Vec3) -> f32 {
        let inverse = self.parent.inverse();
        let local_eye = inverse.transform_point(eye);
        let local_dir = inverse.transform_vector(dir);
        let mut origin = [0.0f32; 3];
        let mut gdir = [0.0f32; 3];
        for axis in 0..3 {
            let size = self.voxel_size[axis];
            if size.abs() < 1e-9 {
                return f32::INFINITY;
            }
            let (e, d) = match axis {
                0 => (local_eye.x, local_dir.x),
                1 => (local_eye.y, local_dir.y),
                _ => (local_eye.z, local_dir.z),
            };
            origin[axis] = ((e as f64 - self.translation[axis]) / size) as f32;
            gdir[axis] = (d as f64 / size) as f32;
        }
        match super::volume::ray_box(self.bounds_min, self.bounds_max, origin, gdir) {
            Some((near, _)) => near,
            None => f32::INFINITY,
        }
    }
}

/// True when a card's centre sits closer to the camera than the entry point of
/// every volume along the ray through it. Such translucent cards are drawn
/// after the volume composite instead of before it.
pub fn card_in_front_of_volumes(eye: Vec3, centre: Vec3, fronts: &[VolumeFront]) -> bool {
    if fronts.is_empty() {
        return false;
    }
    let offset = centre - eye;
    let distance = offset.length();
    if !(distance > 1e-6) || !distance.is_finite() {
        return false;
    }
    let dir = offset / distance;
    let mut nearest = f32::INFINITY;
    for front in fronts {
        let entry = front.entry_distance(eye, dir);
        if entry < nearest {
            nearest = entry;
        }
    }
    distance < nearest
}

/// Supersampled raster state after the base pass: meshes, solid cards and the
/// translucent cards that sit behind the volumes. It keeps the supersampled
/// colour and depth so translucent cards in front of the volumes can be drawn
/// after the volume composite, depth-tested against opaque geometry.
pub struct RasterBase<'a> {
    pub image: Image,
    /// Per output pixel: distance to the nearest opaque surface, `INFINITY`
    /// where nothing opaque was drawn. Volumes clip their rays against this.
    pub opaque: Vec<f32>,
    view: Mat4,
    proj: Mat4,
    eye: Vec3,
    near: f32,
    projectors: Vec<PreparedProjector<'a>>,
    depth: Vec<f32>,
    sw: usize,
    sh: usize,
    w: usize,
    h: usize,
    ss: usize,
}

impl RasterBase<'_> {
    /// Composite the translucent cards flagged in `front` over `image`,
    /// depth-tested against the opaque geometry recorded by the base pass.
    /// The cards are blended back-to-front into their own layer and then
    /// premultiplied over `image`, so the volume composite underneath is kept
    /// wherever the card layer is transparent.
    pub fn overlay_front_cards(
        &self,
        cards: &[CardInstance],
        front: &[bool],
        image: Image,
    ) -> Image {
        if !front.iter().any(|flag| *flag) {
            return image;
        }
        let mut colour = vec![[0.0f32; 4]; self.sw * self.sh];
        let mut depth = self.depth.clone();
        let mut order: Vec<usize> = (0..cards.len()).collect();
        let depth_of = |i: usize| -> f32 {
            let centre = cards[i].world.transform_point(Vec3::ZERO);
            self.view.transform_point(centre).z
        };
        order.sort_by(|&a, &b| {
            depth_of(a).partial_cmp(&depth_of(b)).unwrap_or(std::cmp::Ordering::Equal)
        });
        for i in order {
            let card = &cards[i];
            if !front.get(i).copied().unwrap_or(false) || !(card.opacity > 0.0) {
                continue;
            }
            draw_card(
                card,
                &self.view,
                &self.proj,
                self.eye,
                self.near,
                &self.projectors,
                self.sw,
                self.sh,
                &mut colour,
                &mut depth,
            );
        }
        let layer = if self.ss == 1 {
            colour
        } else {
            downsample(&colour, self.sw, self.sh, self.w, self.h, self.ss)
        };
        let mut out = image;
        for (dst, src) in out.px.iter_mut().zip(layer.iter()) {
            let keep = 1.0 - src[3].clamp(0.0, 1.0);
            for channel in 0..4 {
                dst[channel] = src[channel] + dst[channel] * keep;
            }
        }
        out
    }
}

/// Base pass for volume compositing: meshes, solid cards and every card not
/// flagged in `front`. Translucent cards flagged in `front` are left out so
/// they can be drawn over the volume composite with
/// [`RasterBase::overlay_front_cards`].
pub fn rasterise_projected_base<'a>(
    camera: &'a Camera,
    cards: &[CardInstance],
    meshes: &[MeshInstance],
    lights: &[CompiledLight],
    projectors: &'a [ProjectorInstance],
    settings: &RasterSettings,
    front: &[bool],
) -> RasterBase<'a> {
    let w = settings.width.max(1);
    let h = settings.height.max(1);
    let ss = settings.samples.clamp(1, 8) as usize;
    let sw = w * ss;
    let sh = h * ss;
    let aspect = w as f32 / h as f32;

    // Resolve each plate and matrix once. A plate with no image, or zero
    // opacity, has nothing to contribute and costs nothing per pixel.
    let prepared: Vec<PreparedProjector<'a>> = projectors
        .iter()
        .filter(|p| p.opacity > 0.0 && p.texture.is_some())
        .map(|p| PreparedProjector {
            view_proj: p.camera.view_projection(aspect),
            perspective: p.camera.projection == Projection::Perspective,
            texture: p.texture.as_deref(),
            opacity: p.opacity,
        })
        .collect();

    let mut colour = vec![settings.background; sw * sh];
    let mut depth = vec![f32::INFINITY; sw * sh];

    let view = camera.view();
    let proj = camera.projection(aspect);
    let eye = camera.position();
    let near = camera.near.max(1e-4);

    // Back-to-front by centroid view depth, so transparency blends in the right
    // order. Ties keep their original order, which keeps the result stable.
    let mut order: Vec<usize> = (0..cards.len()).collect();
    let depth_of = |i: usize| -> f32 {
        let centre = cards[i].world.transform_point(Vec3::ZERO);
        view.transform_point(centre).z
    };
    order.sort_by(|&a, &b| {
        depth_of(a).partial_cmp(&depth_of(b)).unwrap_or(std::cmp::Ordering::Equal)
    });

    let occluders: Vec<Occluder> = build_occluders(meshes);
    for instance in meshes {
        draw_mesh(
            instance,
            &view,
            &proj,
            eye,
            near,
            lights,
            &occluders,
            &prepared,
            sw,
            sh,
            &mut colour,
            &mut depth,
        );
    }
    for i in order {
        if front.get(i).copied().unwrap_or(false) {
            continue;
        }
        let card = &cards[i];
        if !(card.opacity > 0.0) {
            continue;
        }
        draw_card(
            card,
            &view,
            &proj,
            eye,
            near,
            &prepared,
            sw,
            sh,
            &mut colour,
            &mut depth,
        );
    }

    let px = if ss == 1 { colour.clone() } else { downsample(&colour, sw, sh, w, h, ss) };
    let opaque = resolve_opaque_distance(&depth, sw, sh, w, h, ss, camera, aspect);
    RasterBase {
        image: Image {
            w,
            h,
            px,
            channels: Default::default(),
            alpha_state: crate::engine::AlphaState::Premultiplied,
            windows: None,
            deep: None,
        },
        opaque,
        view,
        proj,
        eye,
        near,
        projectors: prepared,
        depth,
        sw,
        sh,
        w,
        h,
        ss,
    }
}

/// Same render as [`rasterise_projected`], also returning the opaque depth
/// needed to composite volumes against geometry.
///
/// The second value holds, for every output pixel, the distance from the
/// camera along the pixel ray to the nearest surface that wrote depth, or
/// `INFINITY` where nothing was drawn. With supersampling a block is clipped
/// at its nearest opaque sample when opaque geometry covers at least half of
/// it, and at its farthest covered sample otherwise, so a volume never leaks
/// through the edge of a closer card and no dark halo appears where the card
/// only covers a sliver of the pixel. Cards with `depth_write == false`
/// (translucent particles) and the background do not occlude.
pub fn rasterise_projected_with_depth(
    camera: &Camera,
    cards: &[CardInstance],
    meshes: &[MeshInstance],
    lights: &[CompiledLight],
    projectors: &[ProjectorInstance],
    settings: &RasterSettings,
) -> (Image, Vec<f32>) {
    let base = rasterise_projected_base(camera, cards, meshes, lights, projectors, settings, &[]);
    (base.image, base.opaque)
}

/// Convert the supersampled `z_ndc` buffer into one camera distance per
/// output pixel. Only samples with finite depth are unprojected. When opaque
/// geometry covers at least half of a block its nearest covered sample wins,
/// so a volume never leaks through the edge of a closer card; when it covers
/// less than half, the farthest covered sample is used (which is `INFINITY`
/// for an uncovered block) so a sliver of card does not cut the whole pixel.
#[allow(clippy::too_many_arguments)]
fn resolve_opaque_distance(
    depth: &[f32],
    sw: usize,
    sh: usize,
    w: usize,
    h: usize,
    ss: usize,
    camera: &Camera,
    aspect: f32,
) -> Vec<f32> {
    let inverse = camera.view_projection(aspect).inverse();
    let eye = camera.position();
    let total = (ss * ss) as usize;
    let mut out = vec![f32::INFINITY; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut nearest = f32::INFINITY;
            let mut farthest = f32::INFINITY;
            let mut covered = 0usize;
            for sy in 0..ss {
                let py = y * ss + sy;
                for sx in 0..ss {
                    let px = x * ss + sx;
                    let z = depth[py * sw + px];
                    if !z.is_finite() {
                        continue;
                    }
                    let ndc_x = (px as f32 + 0.5) / sw as f32 * 2.0 - 1.0;
                    let ndc_y = 1.0 - (py as f32 + 0.5) / sh as f32 * 2.0;
                    let Some(world) = inverse
                        .transform_homogeneous(Vec4::new(ndc_x, ndc_y, z, 1.0))
                        .to_cartesian()
                    else {
                        continue;
                    };
                    let distance = (world - eye).length();
                    if !distance.is_finite() {
                        continue;
                    }
                    covered += 1;
                    if distance < nearest {
                        nearest = distance;
                    }
                    if distance > farthest || !farthest.is_finite() {
                        farthest = distance;
                    }
                }
            }
            out[y * w + x] = if covered == 0 {
                f32::INFINITY
            } else if covered * 2 >= total {
                nearest
            } else {
                farthest
            };
        }
    }
    out
}

/// A projector with its matrix and plate resolved for one render.
struct PreparedProjector<'a> {
    view_proj: Mat4,
    perspective: bool,
    texture: Option<&'a Image>,
    opacity: f32,
}

impl PreparedProjector<'_> {
    /// Sample the plate at a world-space surface point, or `None` when the
    /// point falls outside the projector's frame or clipping range.
    fn sample(&self, world: Vec3) -> Option<[f32; 4]> {
        let texture = self.texture?;
        let clip = self.view_proj.transform_homogeneous(Vec4::point(world));
        if self.perspective && clip.w <= 1.0e-6 {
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
        let texel = sample_uv(texture, u, v);
        Some([
            texel[0] * self.opacity,
            texel[1] * self.opacity,
            texel[2] * self.opacity,
            texel[3] * self.opacity,
        ])
    }
}

/// Composite every enabled projector over an already shaded surface colour.
fn apply_projectors(
    mut base: [f32; 4],
    projectors: &[PreparedProjector<'_>],
    world: Vec3,
) -> [f32; 4] {
    for projector in projectors {
        let Some(src) = projector.sample(world) else { continue };
        let keep = 1.0 - src[3].clamp(0.0, 1.0);
        for channel in 0..4 {
            base[channel] = src[channel] + base[channel] * keep;
        }
    }
    base
}

/// A view-space vertex on a card, before projection.
#[derive(Clone, Copy)]
struct ClipVertex {
    pos: Vec3,
    uv: [f32; 2],
    /// World position is carried so a projector can be evaluated per pixel.
    world: Vec3,
}

/// A projected vertex, in pixel space, carrying the perspective terms.
#[derive(Clone, Copy)]
struct ScreenVertex {
    x: f32,
    y: f32,
    /// `1 / w`, linear in screen space. Larger is nearer.
    inv_w: f32,
    u_over_w: f32,
    v_over_w: f32,
    /// `z_ndc / w`, linear in screen space. Smaller is nearer.
    z_over_w: f32,
    /// World position divided by clip `w`, for perspective-correct projector UVs.
    wx_over_w: f32,
    wy_over_w: f32,
    wz_over_w: f32,
}

/// Unit quad corners, counter-clockwise seen from `+Z`, with UVs.
const QUAD: [(Vec3, [f32; 2]); 4] = [
    (Vec3::new(-0.5, -0.5, 0.0), [0.0, 0.0]),
    (Vec3::new(0.5, -0.5, 0.0), [1.0, 0.0]),
    (Vec3::new(0.5, 0.5, 0.0), [1.0, 1.0]),
    (Vec3::new(-0.5, 0.5, 0.0), [0.0, 1.0]),
];

#[allow(clippy::too_many_arguments)]
fn draw_card(
    card: &CardInstance,
    view: &Mat4,
    proj: &Mat4,
    eye: Vec3,
    near: f32,
    projectors: &[PreparedProjector<'_>],
    sw: usize,
    sh: usize,
    colour: &mut [[f32; 4]],
    depth: &mut [f32],
) {
    // Backface culling. A card faces its local +Z, so it is visible when the eye
    // is on that side of the plane.
    if !card.double_sided {
        let normal = card.world.transform_vector(Vec3::Z).normalized();
        let centre = card.world.transform_point(Vec3::ZERO);
        if normal.dot((eye - centre).normalized()) <= 0.0 {
            return;
        }
    }

    let tint = [
        card.tint[0] * card.opacity,
        card.tint[1] * card.opacity,
        card.tint[2] * card.opacity,
        card.opacity,
    ];
    let texture = card.texture.as_deref();

    if !card.bend.is_active() {
        let poly: Vec<ClipVertex> = QUAD
            .iter()
            .map(|(p, uv)| {
                let world = card.world.transform_point(*p);
                ClipVertex {
                    pos: view.transform_point(world),
                    uv: *uv,
                    world,
                }
            })
            .collect();
        draw_polygon(
            &poly,
            proj,
            near,
            projectors,
            sw,
            sh,
            texture,
            tint,
            card.additive,
            card.depth_write,
            colour,
            depth,
        );
        return;
    }

    // Bend moves the control mesh, so each cell becomes its own small quad.
    // Flat cards never pay for this; only a card with a non-zero Bend angle
    // enters the subdivided path.
    let nx = card.subdiv_x.max(1);
    let ny = card.subdiv_y.max(1);
    let grid = card.bend.grid(nx, ny);
    let stride = nx + 1;
    for j in 0..ny {
        let v0 = j as f32 / ny as f32;
        let v1 = (j + 1) as f32 / ny as f32;
        for i in 0..nx {
            let u0 = i as f32 / nx as f32;
            let u1 = (i + 1) as f32 / nx as f32;
            let a = j * stride + i;
            let b = a + 1;
            let c = b + stride;
            let d = a + stride;
            let poly = [
                (grid[a], [u0, v0]),
                (grid[b], [u1, v0]),
                (grid[c], [u1, v1]),
                (grid[d], [u0, v1]),
            ]
            .map(|(p, uv)| {
                let world = card.world.transform_point(p);
                ClipVertex {
                    pos: view.transform_point(world),
                    uv,
                    world,
                }
            });
            draw_polygon(
                &poly,
                proj,
                near,
                projectors,
                sw,
                sh,
                texture,
                tint,
                card.additive,
                card.depth_write,
                colour,
                depth,
            );
        }
    }
}

/// Clip, project and rasterise one convex card-space polygon.
fn draw_polygon(
    poly: &[ClipVertex],
    proj: &Mat4,
    near: f32,
    projectors: &[PreparedProjector<'_>],
    sw: usize,
    sh: usize,
    texture: Option<&Image>,
    tint: [f32; 4],
    additive: bool,
    depth_write: bool,
    colour: &mut [[f32; 4]],
    depth: &mut [f32],
) {
    let poly = clip_near(poly, near);
    if poly.len() < 3 {
        return;
    }
    let mut screen = Vec::with_capacity(poly.len());
    for v in &poly {
        match project(v, proj, sw, sh) {
            Some(s) => screen.push(s),
            None => return,
        }
    }
    for i in 1..screen.len() - 1 {
        raster_triangle(
            [screen[0], screen[i], screen[i + 1]],
            projectors,
            sw,
            sh,
            texture,
            tint,
            additive,
            depth_write,
            colour,
            depth,
        );
    }
}

/// Sutherland–Hodgman clip of a convex polygon against the near plane in view
/// space, keeping the half-space `z <= -near`. UVs are interpolated with the
/// same parameter as the position, so a clipped card keeps its texture aligned.
fn clip_near(poly: &[ClipVertex], near: f32) -> Vec<ClipVertex> {
    let mut out = Vec::with_capacity(poly.len() + 2);
    let n = poly.len();
    if n == 0 {
        return out;
    }
    for i in 0..n {
        let cur = poly[i];
        let prev = poly[(i + n - 1) % n];
        let cur_in = cur.pos.z <= -near;
        let prev_in = prev.pos.z <= -near;
        if cur_in != prev_in {
            let dz = cur.pos.z - prev.pos.z;
            if dz.abs() > 1e-12 {
                let t = (-near - prev.pos.z) / dz;
                out.push(ClipVertex {
                    pos: prev.pos.lerp(cur.pos, t),
                    uv: [prev.uv[0] + (cur.uv[0] - prev.uv[0]) * t, prev.uv[1] + (cur.uv[1] - prev.uv[1]) * t],
                    world: prev.world.lerp(cur.world, t),
                });
            }
        }
        if cur_in {
            out.push(cur);
        }
    }
    out
}

/// Project a view-space vertex into pixel space.
fn project(v: &ClipVertex, proj: &Mat4, sw: usize, sh: usize) -> Option<ScreenVertex> {
    let clip = proj.transform_homogeneous(Vec4::point(v.pos));
    if !clip.w.is_finite() || clip.w.abs() < 1e-6 {
        return None;
    }
    let inv_w = 1.0 / clip.w;
    let ndc_x = clip.x * inv_w;
    let ndc_y = clip.y * inv_w;
    let ndc_z = clip.z * inv_w;
    if !ndc_x.is_finite() || !ndc_y.is_finite() || !ndc_z.is_finite() {
        return None;
    }
    Some(ScreenVertex {
        x: (ndc_x * 0.5 + 0.5) * sw as f32,
        y: (0.5 - ndc_y * 0.5) * sh as f32,
        inv_w,
        u_over_w: v.uv[0] * inv_w,
        v_over_w: v.uv[1] * inv_w,
        z_over_w: ndc_z * inv_w,
        wx_over_w: v.world.x * inv_w,
        wy_over_w: v.world.y * inv_w,
        wz_over_w: v.world.z * inv_w,
    })
}

/// Twice the signed area of the triangle `a b p`. Positive and negative windings
/// are both handled by normalising against the signed area of the whole triangle.
fn edge(a: &ScreenVertex, b: &ScreenVertex, px: f32, py: f32) -> f32 {
    (px - a.x) * (b.y - a.y) - (py - a.y) * (b.x - a.x)
}

#[allow(clippy::too_many_arguments)]
fn raster_triangle(
    tri: [ScreenVertex; 3],
    projectors: &[PreparedProjector<'_>],
    sw: usize,
    sh: usize,
    texture: Option<&Image>,
    tint: [f32; 4],
    additive: bool,
    depth_write: bool,
    colour: &mut [[f32; 4]],
    depth: &mut [f32],
) {
    let [a, mut b, mut c] = tri;
    let signed = edge(&a, &b, c.x, c.y);
    if !signed.is_finite() || signed.abs() < 1e-9 {
        return;
    }
    // Make the winding positive so "inside" is simply every edge function >= 0.
    if signed < 0.0 {
        std::mem::swap(&mut b, &mut c);
    }
    let inv_area = 1.0 / signed.abs();

    let min_x = a.x.min(b.x).min(c.x).floor();
    let max_x = a.x.max(b.x).max(c.x).ceil();
    let min_y = a.y.min(b.y).min(c.y).floor();
    let max_y = a.y.max(b.y).max(c.y).ceil();
    if !(min_x.is_finite() && max_x.is_finite() && min_y.is_finite() && max_y.is_finite()) {
        return;
    }
    let x0 = (min_x.max(0.0) as usize).min(sw);
    let x1 = (max_x.max(0.0) as usize).min(sw);
    let y0 = (min_y.max(0.0) as usize).min(sh);
    let y1 = (max_y.max(0.0) as usize).min(sh);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let row_start = y0 * sw;
    let row_end = y1 * sw;
    colour[row_start..row_end]
        .par_chunks_mut(sw)
        .zip(depth[row_start..row_end].par_chunks_mut(sw))
        .enumerate()
        .for_each(|(ry, (crow, drow))| {
            let py = (y0 + ry) as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let w0 = edge(&b, &c, px, py);
                if w0 < 0.0 {
                    continue;
                }
                let w1 = edge(&c, &a, px, py);
                if w1 < 0.0 {
                    continue;
                }
                let w2 = edge(&a, &b, px, py);
                if w2 < 0.0 {
                    continue;
                }
                let l0 = w0 * inv_area;
                let l1 = w1 * inv_area;
                let l2 = w2 * inv_area;

                let inv_w = l0 * a.inv_w + l1 * b.inv_w + l2 * c.inv_w;
                if !(inv_w > 0.0) {
                    continue;
                }
                let z = (l0 * a.z_over_w + l1 * b.z_over_w + l2 * c.z_over_w) / inv_w;
                if !(z < drow[x]) {
                    continue;
                }

                let u = (l0 * a.u_over_w + l1 * b.u_over_w + l2 * c.u_over_w) / inv_w;
                let v = (l0 * a.v_over_w + l1 * b.v_over_w + l2 * c.v_over_w) / inv_w;
                let texel = match texture {
                    Some(t) => sample_uv(t, u, v),
                    None => [1.0, 1.0, 1.0, 1.0],
                };

                // Premultiplied over: source already carries its own alpha.
                let base = [texel[0] * tint[0], texel[1] * tint[1], texel[2] * tint[2], texel[3] * tint[3]];
                let world = Vec3::new(
                    (l0 * a.wx_over_w + l1 * b.wx_over_w + l2 * c.wx_over_w) / inv_w,
                    (l0 * a.wy_over_w + l1 * b.wy_over_w + l2 * c.wy_over_w) / inv_w,
                    (l0 * a.wz_over_w + l1 * b.wz_over_w + l2 * c.wz_over_w) / inv_w,
                );
                let src = apply_projectors(base, projectors, world);
                let dst = &mut crow[x];
                if additive {
                    // Emissive particles add light. Their translucent texels
                    // must never darken a brighter sprite underneath, which is
                    // what alpha-over does when src.rgb < dst.rgb * src.a.
                    for k in 0..3 {
                        dst[k] += src[k];
                    }
                    dst[3] = (dst[3] + src[3]).min(1.0);
                } else {
                    let keep = 1.0 - src[3].clamp(0.0, 1.0);
                    for k in 0..4 {
                        dst[k] = src[k] + dst[k] * keep;
                    }
                }
                if depth_write {
                    drow[x] = z;
                }
            }
        });
}

/// Bilinear texture sample from normalised coordinates.
///
/// `(0, 0)` is the **bottom-left** of the texture and `(1, 1)` the top-right,
/// matching how a card is UV-mapped and how every compositing application
/// numbers image space. Image rows run top-down, so `v` is flipped here. Sampling
/// outside `[0, 1]` clamps to the edge, which is what a card should do rather
/// than repeating or fading out.
fn sample_uv(img: &Image, u: f32, v: f32) -> [f32; 4] {
    if !u.is_finite() || !v.is_finite() {
        return [0.0; 4];
    }
    let px = u * img.w as f32 - 0.5;
    let py = (1.0 - v) * img.h as f32 - 0.5;
    let fx0 = px.floor();
    let fy0 = py.floor();
    let fx = px - fx0;
    let fy = py - fy0;
    let x0 = fx0 as isize;
    let y0 = fy0 as isize;
    let p00 = img.get_clamped(x0, y0);
    let p10 = img.get_clamped(x0 + 1, y0);
    let p01 = img.get_clamped(x0, y0 + 1);
    let p11 = img.get_clamped(x0 + 1, y0 + 1);
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let top = p00[c] + (p10[c] - p00[c]) * fx;
        let bot = p01[c] + (p11[c] - p01[c]) * fx;
        out[c] = top + (bot - top) * fy;
    }
    out
}

/// Box-filter the supersampled buffer down to the output size. Averaging is
/// correct for premultiplied colour: it filters coverage and colour together.
fn downsample(src: &[[f32; 4]], sw: usize, _sh: usize, w: usize, h: usize, ss: usize) -> Vec<[f32; 4]> {
    let mut out = vec![[0.0f32; 4]; w * h];
    let n = (ss * ss) as f32;
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let mut acc = [0.0f32; 4];
            for sy in 0..ss {
                let base = (y * ss + sy) * sw + x * ss;
                for sx in 0..ss {
                    let p = src[base + sx];
                    acc[0] += p[0];
                    acc[1] += p[1];
                    acc[2] += p[2];
                    acc[3] += p[3];
                }
            }
            row[x] = [acc[0] / n, acc[1] / n, acc[2] / n, acc[3] / n];
        }
    });
    out
}

// ---------------------------------------------------------------------------
// Lit mesh path
// ---------------------------------------------------------------------------

/// Vertex of a mesh triangle before projection. It carries both view-space
/// position (for clipping and the depth test) and world-space position/normal
/// (for lighting), which is why card and mesh clipping stay separate.
#[derive(Clone, Copy)]
struct LitVertex {
    pos: Vec3,
    world: Vec3,
    normal: Vec3,
    uv: [f32; 2],
}

#[derive(Clone, Copy)]
struct LitScreenVertex {
    x: f32,
    y: f32,
    inv_w: f32,
    z_over_w: f32,
    u_over_w: f32,
    v_over_w: f32,
    wx_over_w: f32,
    wy_over_w: f32,
    wz_over_w: f32,
    nx_over_w: f32,
    ny_over_w: f32,
    nz_over_w: f32,
}

fn clip_near_lit(poly: &[LitVertex], near: f32) -> Vec<LitVertex> {
    let mut out = Vec::with_capacity(poly.len() + 2);
    let n = poly.len();
    if n == 0 {
        return out;
    }
    for i in 0..n {
        let cur = poly[i];
        let prev = poly[(i + n - 1) % n];
        let cur_in = cur.pos.z <= -near;
        let prev_in = prev.pos.z <= -near;
        if cur_in != prev_in {
            let dz = cur.pos.z - prev.pos.z;
            if dz.abs() > 1e-12 {
                let t = (-near - prev.pos.z) / dz;
                let mix = |a: f32, b: f32| a + (b - a) * t;
                out.push(LitVertex {
                    pos: prev.pos.lerp(cur.pos, t),
                    world: prev.world.lerp(cur.world, t),
                    normal: prev.normal.lerp(cur.normal, t),
                    uv: [mix(prev.uv[0], cur.uv[0]), mix(prev.uv[1], cur.uv[1])],
                });
            }
        }
        if cur_in {
            out.push(cur);
        }
    }
    out
}

fn project_lit(v: &LitVertex, proj: &Mat4, sw: usize, sh: usize) -> Option<LitScreenVertex> {
    let clip = proj.transform_homogeneous(Vec4::point(v.pos));
    if !clip.w.is_finite() || clip.w.abs() < 1e-6 {
        return None;
    }
    let inv_w = 1.0 / clip.w;
    Some(LitScreenVertex {
        x: (clip.x * inv_w * 0.5 + 0.5) * sw as f32,
        y: (0.5 - clip.y * inv_w * 0.5) * sh as f32,
        inv_w,
        z_over_w: clip.z * inv_w * inv_w,
        u_over_w: v.uv[0] * inv_w,
        v_over_w: v.uv[1] * inv_w,
        wx_over_w: v.world.x * inv_w,
        wy_over_w: v.world.y * inv_w,
        wz_over_w: v.world.z * inv_w,
        nx_over_w: v.normal.x * inv_w,
        ny_over_w: v.normal.y * inv_w,
        nz_over_w: v.normal.z * inv_w,
    })
}

/// One deterministic sample of a light's emission at a surface point.
#[derive(Clone, Copy)]
pub(crate) struct LightSample {
    /// Unit vector from the surface towards this sample.
    pub(crate) direction: Vec3,
    /// Effective linear RGB reaching the surface, already attenuated.
    pub(crate) colour: [f32; 3],
    /// Distance to the sample, or infinity for directional and ambient lights.
    pub(crate) distance: f32,
}

pub(crate) fn light_samples(light: &CompiledLight, world: Vec3, n: Vec3) -> Vec<LightSample> {
    let strength = light.intensity;
    match light.kind {
        LightKind::Hdri => {
            // One deterministic hemispherical integral replaces a punctual
            // sample. The direction is the normal so any generic caller that
            // still uses N·L sees a uniform term; the rasteriser handles this
            // kind separately and applies only the Lambert response.
            let Some(map) = light.hdri_map.as_ref() else {
                return vec![];
            };
            let irradiance = map.diffuse(n, light.hdri_rotation, light.hdri_samples);
            vec![LightSample {
                direction: n,
                colour: [
                    light.colour[0] * strength * irradiance[0],
                    light.colour[1] * strength * irradiance[1],
                    light.colour[2] * strength * irradiance[2],
                ],
                distance: f32::INFINITY,
            }]
        }
        LightKind::Point => {
            let origin = light.world.transform_point(Vec3::ZERO);
            let delta = origin - world;
            let d = delta.length();
            let l = if d > 1.0e-5 { delta * (1.0 / d) } else { n };
            // Smooth quadratic-style falloff that reaches exactly zero at the
            // light's range, so a point light never lights the whole scene.
            let t = (1.0 - d / light.range).max(0.0);
            let atten = strength * t * t;
            vec![LightSample {
                direction: l,
                colour: [
                    light.colour[0] * atten,
                    light.colour[1] * atten,
                    light.colour[2] * atten,
                ],
                distance: d,
            }]
        }
        LightKind::Direct => {
            // A directional light shines along its local -Z, so the direction
            // from the surface back to the light is its local +Z.
            let l = light.world.transform_vector(Vec3::Z);
            let l = if l.length() > 1.0e-5 { l.normalized() } else { n };
            vec![LightSample {
                direction: l,
                colour: [
                    light.colour[0] * strength,
                    light.colour[1] * strength,
                    light.colour[2] * strength,
                ],
                distance: f32::INFINITY,
            }]
        }
        LightKind::Ambient => {
            // Passing the surface normal makes N·L exactly one, i.e. a uniform
            // term with no directional bias.
            let a = strength * 0.35;
            vec![LightSample {
                direction: n,
                colour: [
                    light.colour[0] * a,
                    light.colour[1] * a,
                    light.colour[2] * a,
                ],
                distance: f32::INFINITY,
            }]
        }
        LightKind::Spot => {
            // A Spot emits along its local -Z, like a camera looks down -Z.
            // The sample direction is still surface -> emitter, so an existing
            // shadow ray can occlude it exactly like a point light.
            let origin = light.world.transform_point(Vec3::ZERO);
            let delta = origin - world;
            let d = delta.length();
            if d < 1.0e-5 || d > light.range {
                return vec![];
            }
            let l = delta * (1.0 / d);
            let axis = light.world.transform_vector(Vec3::new(0.0, 0.0, -1.0));
            let forward = if axis.length() > 1.0e-5 { axis.normalized() } else { Vec3::Z };
            let cos_theta = -forward.dot(l);
            let (cos_outer, cos_inner) = spot_cosines(light.spot_angle, light.spot_penumbra);
            let cone = spot_weight(cos_theta, cos_outer, cos_inner);
            if cone <= 0.0 {
                return vec![];
            }
            let t = (1.0 - d / light.range).max(0.0);
            let atten = strength * t * t * cone;
            vec![LightSample {
                direction: l,
                colour: [
                    light.colour[0] * atten,
                    light.colour[1] * atten,
                    light.colour[2] * atten,
                ],
                distance: d,
            }]
        }
        LightKind::Planar => {
            // The former Planar type is now a genuine rectangular area light.
            // Samples are stratified over the emitter and divided by their
            // count, so increasing quality does not increase brightness.
            let count = light.area_samples.clamp(1, 16);
            let grid = (count as f32).sqrt().ceil() as usize;
            let inv = 1.0 / count as f32;
            let mut out = Vec::with_capacity(count);
            for i in 0..count {
                let u = ((i % grid) as f32 + 0.5) / grid as f32 - 0.5;
                let v = ((i / grid) as f32 + 0.5) / grid as f32 - 0.5;
                let point = light.world.transform_point(Vec3::new(
                    u * light.area_width,
                    v * light.area_height,
                    0.0,
                ));
                let delta = point - world;
                let d = delta.length();
                if d < 1.0e-5 || d > light.range {
                    continue;
                }
                let falloff = 1.0 / (1.0 + (d / light.range) * (d / light.range));
                let atten = strength * inv * falloff;
                out.push(LightSample {
                    direction: delta * (1.0 / d),
                    colour: [
                        light.colour[0] * atten,
                        light.colour[1] * atten,
                        light.colour[2] * atten,
                    ],
                    distance: d,
                });
            }
            out
        }
    }
}

pub(crate) fn light_affects(light: &CompiledLight, node: NodeId, name: &str) -> bool {
    let matches = |target: &str| {
        target == name || target.parse::<NodeId>().map(|id| id == node).unwrap_or(false)
    };
    match light.link_mode {
        LightLinkMode::All => true,
        LightLinkMode::Include => light.link_targets.iter().any(|t| matches(t)),
        LightLinkMode::Exclude => !light.link_targets.iter().any(|t| matches(t)),
    }
}

fn hash_unit(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    x ^= x >> 16;
    x = x.wrapping_mul(2246822519);
    x ^= x >> 13;
    (x & 0xffff) as f32 / 65535.0
}

fn jitter_direction(
    direction: Vec3,
    amount: f32,
    px: u32,
    py: u32,
    light_id: u32,
    sample: u32,
) -> Vec3 {
    if amount <= 0.0 {
        return direction;
    }
    let up = if direction.dot(Vec3::Y).abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let tangent = direction.cross(up).normalized();
    let bitangent = direction.cross(tangent).normalized();
    let seed = px
        .wrapping_mul(73856093)
        .wrapping_add(py.wrapping_mul(19349663))
        .wrapping_add(light_id.wrapping_mul(83492791))
        .wrapping_add(sample.wrapping_mul(2654435761));
    let a = (hash_unit(seed) * 2.0 - 1.0) * amount.to_radians();
    let b = (hash_unit(seed ^ 0x9e3779b9) * 2.0 - 1.0) * amount.to_radians();
    (direction + tangent * a + bitangent * b).normalized()
}

fn ray_hits_triangle(origin: Vec3, direction: Vec3, max_distance: f32, tri: &[Vec3; 3]) -> bool {
    let e1 = tri[1] - tri[0];
    let e2 = tri[2] - tri[0];
    let p = direction.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1.0e-8 {
        return false;
    }
    let inv = 1.0 / det;
    let t = origin - tri[0];
    let u = t.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let q = t.cross(e1);
    let v = direction.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let distance = e2.dot(q) * inv;
    distance > 1.0e-4 && distance < max_distance
}

pub(crate) fn shadow_visibility(
    light: &CompiledLight,
    sample: &LightSample,
    world: Vec3,
    normal: Vec3,
    receiver: NodeId,
    occluders: &[Occluder],
    px: u32,
    py: u32,
) -> f32 {
    if !light.cast_shadow
        || light.kind == LightKind::Ambient
        || light.kind == LightKind::Hdri
        || occluders.is_empty()
    {
        return 1.0;
    }
    // One jittered ray per pixel gives a crisp but dithered edge. Averaging a
    // small fixed tap count turns that into a visible penumbra while staying
    // deterministic, which is what "softness" is meant to control here.
    const TAPS: u32 = 4;
    let taps = if light.shadow_softness > 0.0 { TAPS } else { 1 };
    // Rays cast from a surface against its own mesh need a larger offset than
    // inter-object rays: the origin sits on a triangle of that same mesh, so a
    // small bias leaves the far edge of the corner within the hit test. The
    // sideways jitter is scaled down as well, otherwise grazing pixels would
    // step back inside the surface and acne would appear along the silhouette.
    let bias = light.shadow_bias * if light.self_shadow { 3.0 } else { 1.0 };
    let jitter_bias = bias * if light.self_shadow { 0.25 } else { 1.0 };
    let max_distance = if sample.distance.is_finite() {
        (sample.distance - bias * 2.0).max(1.0e-4)
    } else {
        1.0e6
    };
    let mut visible = 0.0;
    for tap in 0..taps {
        let jittered = jitter_direction(
            sample.direction,
            light.shadow_softness,
            px,
            py,
            light.node as u32,
            tap,
        );
        let origin = world + normal * bias + jittered * jitter_bias;
        let blocked = occluders.iter().any(|o| {
            if o.node == receiver && !light.self_shadow {
                return false;
            }
            o.triangles.iter().any(|tri| ray_hits_triangle(origin, jittered, max_distance, tri))
        });
        if !blocked {
            visible += 1.0;
        }
    }
    visible / taps as f32
}

/// Deterministic ambient occlusion for image-based lighting.
///
/// HDRI irradiance is integrated over the whole hemisphere, so a punctual
/// shadow ray would be meaningless. Here a small cosine-weighted ray set asks
/// whether nearby scene geometry blocks that hemisphere instead. The same ray
/// set darkens the specular lookup, which keeps reflections from glowing
/// through a neighbouring object.
fn hdri_ambient_occlusion(
    light: &CompiledLight,
    world: Vec3,
    normal: Vec3,
    receiver: NodeId,
    occluders: &[Occluder],
    px: u32,
    py: u32,
) -> f32 {
    let strength = light.hdri_ao_strength.clamp(0.0, 1.0);
    if strength <= 0.0 || occluders.is_empty() {
        return 1.0;
    }
    let count = light.hdri_ao_samples.clamp(1, 16);
    let radius = light.hdri_ao_radius.max(0.01);
    let bias = light.shadow_bias.max(0.0);
    let up = if normal.dot(Vec3::Y).abs() > 0.999 { Vec3::X } else { Vec3::Y };
    let tangent = up.cross(normal).normalized();
    let bitangent = normal.cross(tangent).normalized();
    let origin = world + normal * bias;
    let light_id = light.node as u32;
    let mut visible = 0.0;
    for sample in 0..count {
        let seed = px
            .wrapping_mul(73856093)
            .wrapping_add(py.wrapping_mul(19349663))
            .wrapping_add(light_id.wrapping_mul(83492791))
            .wrapping_add((sample as u32).wrapping_mul(2654435761));
        let r1 = hash_unit(seed);
        let r2 = hash_unit(seed ^ 0x9e37_79b9);
        let phi = std::f32::consts::TAU * r1;
        let r = r2.sqrt();
        let local = Vec3::new(
            r * phi.cos(),
            (1.0 - r2).max(0.0).sqrt(),
            r * phi.sin(),
        );
        let direction = tangent * local.x + normal * local.y + bitangent * local.z;
        let ray_origin = origin + direction * bias;
        let blocked = occluders.iter().any(|o| {
            if o.node == receiver {
                return false;
            }
            o.triangles.iter().any(|tri| ray_hits_triangle(ray_origin, direction, radius, tri))
        });
        if !blocked {
            visible += 1.0;
        }
    }
    let visibility = visible / count as f32;
    1.0 - (1.0 - visibility) * strength
}

/// Draw one imported triangle mesh with PBR shading.
#[allow(clippy::too_many_arguments)]
fn draw_mesh(
    instance: &MeshInstance,
    view: &Mat4,
    proj: &Mat4,
    eye: Vec3,
    near: f32,
    lights: &[CompiledLight],
    occluders: &[Occluder],
    projectors: &[PreparedProjector<'_>],
    sw: usize,
    sh: usize,
    colour: &mut [[f32; 4]],
    depth: &mut [f32],
) {
    let mesh = &instance.mesh;
    if mesh.indices.len() < 3 {
        return;
    }
    let normal_m = instance
        .world
        .try_inverse()
        .map(|m| m.transpose())
        .unwrap_or(Mat4::IDENTITY);
    for triangle in mesh.indices.chunks_exact(3) {
        let face_normal = {
            let (Some(a), Some(b), Some(c)) = (
                mesh.vertices.get(triangle[0] as usize),
                mesh.vertices.get(triangle[1] as usize),
                mesh.vertices.get(triangle[2] as usize),
            ) else {
                continue;
            };
            let wa = instance.world.transform_point(a.position);
            let wb = instance.world.transform_point(b.position);
            let wc = instance.world.transform_point(c.position);
            let n = (wb - wa).cross(wc - wa);
            if n.length() > 1.0e-8 { n.normalized() } else { Vec3::Z }
        };
        let corner = |i: usize| -> Option<LitVertex> {
            let v = mesh.vertices.get(i as usize)?;
            let mut world = instance.world.transform_point(v.position);
            let transformed = normal_m.transform_vector(v.normal);
            let normal = if transformed.length() > 1.0e-8 {
                transformed.normalized()
            } else {
                face_normal
            };
            if let Some(disp) = instance.material.displacement.as_ref() {
                world = disp.displace_world(world, normal, v.uv, &instance.world);
            }
            Some(LitVertex {
                pos: view.transform_point(world),
                world,
                normal,
                uv: v.uv,
            })
        };
        let (Some(a), Some(b), Some(c)) = (
            corner(triangle[0] as usize),
            corner(triangle[1] as usize),
            corner(triangle[2] as usize),
        ) else {
            continue;
        };
        if !instance.material.double_sided {
            let face = (b.world - a.world).cross(c.world - a.world);
            let centre = (a.world + b.world + c.world) * (1.0 / 3.0);
            if face.dot(eye - centre) <= 0.0 {
                continue;
            }
        }
        let clipped = clip_near_lit(&[a, b, c], near);
        if clipped.len() < 3 {
            continue;
        }
        let Some(first) = project_lit(&clipped[0], proj, sw, sh) else { continue };
        for i in 1..clipped.len() - 1 {
            let (Some(second), Some(third)) =
                (project_lit(&clipped[i], proj, sw, sh), project_lit(&clipped[i + 1], proj, sw, sh))
            else {
                continue;
            };
            raster_lit_triangle(
                [first, second, third],
                &instance.material,
                eye,
                lights,
                occluders,
                projectors,
                instance.node,
                &instance.name,
                sw,
                sh,
                colour,
                depth,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn raster_lit_triangle(
    tri: [LitScreenVertex; 3],
    material: &PbrMaterial,
    eye: Vec3,
    lights: &[CompiledLight],
    occluders: &[Occluder],
    projectors: &[PreparedProjector<'_>],
    receiver: NodeId,
    receiver_name: &str,
    sw: usize,
    sh: usize,
    colour: &mut [[f32; 4]],
    depth: &mut [f32],
) {
    let [a, mut b, mut c] = tri;
    let signed = edge_screen(&a, &b, c.x, c.y);
    if !signed.is_finite() || signed.abs() < 1e-9 {
        return;
    }
    if signed < 0.0 {
        std::mem::swap(&mut b, &mut c);
    }
    let inv_area = 1.0 / signed.abs();
    let min_x = a.x.min(b.x).min(c.x).floor();
    let max_x = a.x.max(b.x).max(c.x).ceil();
    let min_y = a.y.min(b.y).min(c.y).floor();
    let max_y = a.y.max(b.y).max(c.y).ceil();
    if !(min_x.is_finite() && max_x.is_finite() && min_y.is_finite() && max_y.is_finite()) {
        return;
    }
    let x0 = (min_x.max(0.0) as usize).min(sw);
    let x1 = (max_x.max(0.0) as usize).min(sw);
    let y0 = (min_y.max(0.0) as usize).min(sh);
    let y1 = (max_y.max(0.0) as usize).min(sh);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    colour[y0 * sw..y1 * sw]
        .par_chunks_mut(sw)
        .zip(depth[y0 * sw..y1 * sw].par_chunks_mut(sw))
        .enumerate()
        .for_each(|(ry, (crow, drow))| {
            let py = (y0 + ry) as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let w0 = edge_screen(&b, &c, px, py);
                if w0 < 0.0 { continue; }
                let w1 = edge_screen(&c, &a, px, py);
                if w1 < 0.0 { continue; }
                let w2 = edge_screen(&a, &b, px, py);
                if w2 < 0.0 { continue; }
                let l0 = w0 * inv_area;
                let l1 = w1 * inv_area;
                let l2 = w2 * inv_area;
                let inv_w = l0 * a.inv_w + l1 * b.inv_w + l2 * c.inv_w;
                if !(inv_w > 0.0) { continue; }
                let z = (l0 * a.z_over_w + l1 * b.z_over_w + l2 * c.z_over_w) / inv_w;
                if !(z < drow[x]) { continue; }

                let u = (l0 * a.u_over_w + l1 * b.u_over_w + l2 * c.u_over_w) / inv_w;
                let v = (l0 * a.v_over_w + l1 * b.v_over_w + l2 * c.v_over_w) / inv_w;
                let world = Vec3::new(
                    (l0 * a.wx_over_w + l1 * b.wx_over_w + l2 * c.wx_over_w) / inv_w,
                    (l0 * a.wy_over_w + l1 * b.wy_over_w + l2 * c.wy_over_w) / inv_w,
                    (l0 * a.wz_over_w + l1 * b.wz_over_w + l2 * c.wz_over_w) / inv_w,
                );
                let normal = Vec3::new(
                    l0 * a.nx_over_w + l1 * b.nx_over_w + l2 * c.nx_over_w,
                    l0 * a.ny_over_w + l1 * b.ny_over_w + l2 * c.ny_over_w,
                    l0 * a.nz_over_w + l1 * b.nz_over_w + l2 * c.nz_over_w,
                );
                let normal = if normal.length() > 1.0e-8 { normal.normalized() } else { Vec3::Y };
                let view_dir = (eye - world).normalized();
                let albedo = material.albedo_at([u, v]);

                if let Some(cutoff) = material.cutoff_at([u, v]) {
                    if albedo[3] < cutoff {
                        continue;
                    }
                }
                let mut shaded = [0.0f32; 4];
                for light in lights {
                    if !light_affects(light, receiver, receiver_name) {
                        continue;
                    }
                    for sample in light_samples(light, world, normal) {
                        if sample.colour[0] <= 0.0
                            && sample.colour[1] <= 0.0
                            && sample.colour[2] <= 0.0
                        {
                            continue;
                        }
                        let visibility = shadow_visibility(
                            light,
                            &sample,
                            world,
                            normal,
                            receiver,
                            occluders,
                            px as u32,
                            py as u32,
                        );
                        if visibility <= 0.0 {
                            continue;
                        }
                        if light.kind == LightKind::Hdri {
                            // Diffuse irradiance is already integrated over
                            // the hemisphere. Reflections read the mipped
                            // radiance map along the mirror direction, then
                            // both terms share the same scene-aware AO factor.
                            let mut env = environment_diffuse(
                                material,
                                [u, v],
                                albedo,
                                sample.colour,
                            );
                            if let Some(map) = light.hdri_map.as_ref() {
                                let reflected = normal * (2.0 * normal.dot(view_dir)) - view_dir;
                                let radiance = map.sample_radiance(
                                    reflected,
                                    light.hdri_rotation,
                                    material.roughness_at([u, v]),
                                );
                                let spec = environment_specular(
                                    material,
                                    [u, v],
                                    albedo,
                                    normal,
                                    view_dir,
                                    radiance,
                                    light.hdri_specular,
                                );
                                for channel in 0..3 {
                                    env[channel] += spec[channel]
                                        * light.colour[channel]
                                        * light.intensity;
                                }
                            }
                            let ao = hdri_ambient_occlusion(
                                light, world, normal, receiver, occluders, px as u32, py as u32,
                            );
                            shaded[0] += env[0] * ao;
                            shaded[1] += env[1] * ao;
                            shaded[2] += env[2] * ao;
                            continue;
                        }
                        let c = shade_pbr_at(
                            material,
                            albedo,
                            [u, v],
                            normal,
                            view_dir,
                            sample.direction,
                            sample.colour,
                        );
                        shaded[0] += c[0] * visibility;
                        shaded[1] += c[1] * visibility;
                        shaded[2] += c[2] * visibility;
                    }
                }
                // A small ambient floor keeps imported geometry legible in a
                // scene with no lights wired yet.
                shaded[0] += albedo[0] * 0.04 + material.emissive[0];
                shaded[1] += albedo[1] * 0.04 + material.emissive[1];
                shaded[2] += albedo[2] * 0.04 + material.emissive[2];
                shaded[3] = albedo[3];
                let shaded = apply_projectors(shaded, projectors, world);

                let dst = &mut crow[x];
                let keep = 1.0 - shaded[3].clamp(0.0, 1.0);
                for k in 0..4 {
                    dst[k] = shaded[k] + dst[k] * keep;
                }
                drow[x] = z;
            }
        });
}

/// Same edge test as cards, for the lit vertex layout.
fn edge_screen(a: &LitScreenVertex, b: &LitScreenVertex, px: f32, py: f32) -> f32 {
    (px - a.x) * (b.y - a.y) - (py - a.y) * (b.x - a.x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::scene::camera::Projection;
    use crate::engine::scene::{BendAxis, Displacement, DisplacementDirection, HdriMap};

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    /// A card that exactly fills the frame at distance `d`.
    fn framing_card(cam: &Camera, d: f32, aspect: f32, texture: Option<Arc<Image>>) -> CardInstance {
        // A card that exactly fills the frame at distance `d`. An orthographic
        // camera has no distance falloff, so the frame height is its own knob.
        let height = match cam.projection {
            Projection::Orthographic => cam.ortho_height,
            Projection::Perspective => {
                2.0 * (cam.fov_y_deg(aspect) * 0.5).to_radians().tan() * d
            }
        };
        let width = height * aspect;
        let world = Mat4::translation(Vec3::new(0.0, 0.0, -d)) * Mat4::scaling(Vec3::new(width, height, 1.0));
        CardInstance {
            world,
            texture,
            opacity: 1.0,
            tint: [1.0, 1.0, 1.0],
            double_sided: false,
            additive: false,
            depth_write: true,
            subdiv_x: 1,
            subdiv_y: 1,
            bend: Bend::OFF,
        }
    }

    fn settings(w: usize, h: usize, samples: u32) -> RasterSettings {
        RasterSettings { width: w, height: h, background: [0.0; 4], samples }
    }

    fn solid(w: usize, h: usize, c: [f32; 4]) -> Arc<Image> {
        Arc::new(Image::filled(w, h, c))
    }

    fn at(img: &Image, x: usize, y: usize) -> [f32; 4] {
        img.px[y * img.w + x]
    }

    #[test]
    fn empty_scene_returns_the_background() {
        let cam = Camera::default();
        let s = RasterSettings { background: [0.1, 0.2, 0.3, 1.0], ..settings(32, 18, 1) };
        let img = rasterise(&cam, &[], &s);
        assert_eq!(img.w, 32);
        assert_eq!(img.h, 18);
        for p in &img.px {
            assert_eq!(*p, [0.1, 0.2, 0.3, 1.0]);
        }
    }

    /// A card sized to the frustum must cover the frame and be opaque at the
    /// centre. This pins the projection, the UV mapping and the fill together.
    #[test]
    fn framing_card_covers_the_frame() {
        let cam = Camera::default();
        let aspect = 16.0 / 9.0;
        let cards = vec![framing_card(&cam, 10.0, aspect, Some(solid(4, 4, [0.5, 0.25, 0.125, 1.0])))];
        let img = rasterise(&cam, &cards, &settings(160, 90, 2));

        let centre = at(&img, 80, 45);
        assert!(close(centre[0], 0.5, 1e-3), "{centre:?}");
        assert!(close(centre[1], 0.25, 1e-3), "{centre:?}");
        assert!(close(centre[3], 1.0, 1e-3), "{centre:?}");

        // A card sized to the frustum covers the frame corner to corner: the
        // pixel centres sit just inside the card edge.
        for (x, y) in [(0, 0), (159, 0), (0, 89), (159, 89)] {
            let p = at(&img, x, y);
            assert!(p[3] > 0.99, "corner ({x},{y}) should be covered: {p:?}");
        }
    }

    /// The depth test must resolve overlapping cards regardless of the order they
    /// are handed to the rasteriser.
    #[test]
    fn depth_test_resolves_overlap_in_both_orders() {
        let cam = Camera::default();
        let aspect = 1.0;
        let red = [1.0, 0.0, 0.0, 1.0];
        let blue = [0.0, 0.0, 1.0, 1.0];
        let near = framing_card(&cam, 5.0, aspect, Some(solid(2, 2, red)));
        let far = framing_card(&cam, 10.0, aspect, Some(solid(2, 2, blue)));

        for cards in [vec![near.clone(), far.clone()], vec![far, near]] {
            let img = rasterise(&cam, &cards, &settings(64, 64, 1));
            let c = at(&img, 32, 32);
            assert!(close(c[0], 1.0, 1e-4) && close(c[2], 0.0, 1e-4), "{c:?}");
        }
    }

    /// A near transparent card must blend over the opaque card behind it, not
    /// hide it. This is why cards are sorted instead of relying on the depth test
    /// alone.
    #[test]
    fn transparency_blends_over_the_card_behind() {
        let cam = Camera::default();
        let aspect = 1.0;
        let mut front = framing_card(&cam, 5.0, aspect, Some(solid(2, 2, [0.0, 0.0, 1.0, 1.0])));
        front.opacity = 0.5;
        let back = framing_card(&cam, 10.0, aspect, Some(solid(2, 2, [1.0, 0.0, 0.0, 1.0])));

        // Front card handed in first, to prove the sort does the work.
        let img = rasterise(&cam, &[front, back], &settings(64, 64, 1));
        let c = at(&img, 32, 32);
        // 50% blue over opaque red: red survives at half strength.
        assert!(close(c[0], 0.5, 1e-3), "{c:?}");
        assert!(close(c[2], 0.5, 1e-3), "{c:?}");
        assert!(close(c[3], 1.0, 1e-3), "{c:?}");
    }

    /// A card facing away is culled unless it is double sided.
    #[test]
    fn backface_culling_respects_double_sided() {
        let cam = Camera::default();
        // Rotated 180° about Y: the visible face now points away from the eye.
        let world = Mat4::translation(Vec3::new(0.0, 0.0, -10.0))
            * Mat4::rotation_y(180.0)
            * Mat4::scaling(Vec3::new(2.0, 2.0, 1.0));

        let single = CardInstance::plain(world);
        let img = rasterise(&cam, &[single], &settings(32, 32, 1));
        assert!(img.px.iter().all(|p| p[3] == 0.0), "should have been culled");

        let double = CardInstance { double_sided: true, ..CardInstance::plain(world) };
        let img = rasterise(&cam, &[double], &settings(32, 32, 1));
        assert!(close(at(&img, 16, 16)[3], 1.0, 1e-4), "double sided card must draw");
    }

    #[test]
    fn additive_particles_never_darken_a_brighter_sprite() {
        let cam = Camera::default();
        let mut bright = Image::new(2, 2);
        for p in &mut bright.px {
            *p = [1.0, 0.8, 0.0, 1.0];
        }
        let mut dim_edge = Image::new(2, 2);
        for p in &mut dim_edge.px {
            // Premultiplied: dim RGB with a small alpha. Alpha-over would
            // replace part of the brighter card with this darker value.
            *p = [0.1, 0.05, 0.0, 0.2];
        }
        let behind = framing_card(&cam, 6.0, 1.0, Some(Arc::new(bright)));
        let front = CardInstance {
            additive: true,
            depth_write: false,
            ..framing_card(&cam, 4.0, 1.0, Some(Arc::new(dim_edge)))
        };
        let additive = rasterise(&cam, &[behind.clone(), front], &settings(32, 32, 1));
        let over = rasterise(&cam, &[behind], &settings(32, 32, 1));
        let a = at(&additive, 16, 16);
        let o = at(&over, 16, 16);
        assert!(a[0] > o[0] + 1e-3, "additive card must add light: {o:?} -> {a:?}");
        assert!(a[1] > o[1] + 1e-3, "additive card must add green too");
    }

    /// Bend must change the rasterised geometry, not only the viewport
    /// wireframe. An orthographic camera makes the compressed arc easy to
    /// measure: the bent card covers fewer pixels than the flat one.
    #[test]
    fn bend_deforms_the_rasterised_surface() {
        let cam = Camera {
            projection: Projection::Orthographic,
            ..Camera::default()
        };
        let flat = framing_card(&cam, 4.0, 1.0, None);
        let flat_img = rasterise(&cam, &[flat.clone()], &settings(64, 64, 1));
        let flat_pixels = flat_img.px.iter().filter(|p| p[3] > 0.5).count();
        assert!(flat_pixels > 3900, "flat reference card should fill the frame: {flat_pixels}");

        let span = flat.world.transform_vector(Vec3::X).length();
        let bent = CardInstance {
            bend: Bend::new(90.0, BendAxis::Y, 0.0, span),
            subdiv_x: 10,
            subdiv_y: 10,
            ..flat
        };
        let bent_img = rasterise(&cam, &[bent], &settings(64, 64, 1));
        let bent_pixels = bent_img.px.iter().filter(|p| p[3] > 0.5).count();
        assert!(
            bent_pixels > 0 && bent_pixels < flat_pixels - 200,
            "bend should narrow the silhouette: flat={flat_pixels}, bent={bent_pixels}"
        );
    }

    fn clip_vertex(z: f32, u: f32) -> ClipVertex {
        ClipVertex {
            pos: Vec3::new(0.0, 0.0, z),
            uv: [u, 0.0],
            world: Vec3::ZERO,
        }
    }

    /// A quad with two vertices in front of the near plane and two behind must
    /// come back as a quad whose vertices are all in front, with the new edge
    /// sitting exactly on the near plane and the UVs interpolated with the same
    /// parameter as the position.
    #[test]
    fn near_clipping_cuts_on_the_plane_and_interpolates_uv() {
        // UVs vary along both crossing edges, so the interpolated values are
        // meaningful rather than trivially equal to an endpoint.
        let poly = [
            clip_vertex(-5.0, 0.0),
            clip_vertex(-5.0, 0.25),
            clip_vertex(5.0, 0.75),
            clip_vertex(5.0, 1.0),
        ];
        let out = clip_near(&poly, 1.0);
        assert_eq!(out.len(), 4);
        for v in &out {
            assert!(v.pos.z <= -1.0 + 1e-5, "vertex behind the near plane: {:?}", v.pos);
        }
        // The two new vertices sit on z = -1, 60% and 40% along their edges.
        let cut: Vec<&ClipVertex> = out.iter().filter(|v| (v.pos.z + 1.0).abs() < 1e-5).collect();
        assert_eq!(cut.len(), 2);
        assert!(close(cut[0].uv[0], 0.4, 1e-5), "{:?}", cut[0].uv);
        assert!(close(cut[1].uv[0], 0.45, 1e-5), "{:?}", cut[1].uv);
    }

    #[test]
    fn near_clipping_leaves_front_faces_and_drops_back_faces() {
        let front = [
            clip_vertex(-9.0, 0.0),
            clip_vertex(-9.0, 1.0),
            clip_vertex(-2.0, 1.0),
            clip_vertex(-2.0, 0.0),
        ];
        assert_eq!(clip_near(&front, 1.0).len(), 4);

        let behind = [
            clip_vertex(3.0, 0.0),
            clip_vertex(3.0, 1.0),
            clip_vertex(8.0, 1.0),
            clip_vertex(8.0, 0.0),
        ];
        assert!(clip_near(&behind, 1.0).is_empty());
    }

    /// A card that straddles the near plane must render finite values and must
    /// not wrap around to paint the whole frame, which is what the perspective
    /// divide would do without clipping.
    #[test]
    fn straddling_card_renders_a_bounded_region() {
        let cam = Camera { near: 1.0, ..Camera::default() };
        // Tilted steeply about X and placed just in front of the eye, so the
        // upper part of the card is behind the camera and the lower part is in
        // front of it.
        let world = Mat4::translation(Vec3::new(0.0, 0.0, -2.0))
            * Mat4::rotation_x(-60.0)
            * Mat4::scaling(Vec3::new(2.0, 8.0, 1.0));
        let card = CardInstance { double_sided: true, ..CardInstance::plain(world) };
        let img = rasterise(&cam, &[card], &settings(64, 64, 1));

        assert!(img.px.iter().all(|p| p.iter().all(|v| v.is_finite())));
        let drawn = img.px.iter().filter(|p| p[3] > 0.5).count();
        assert!(drawn > 0, "nothing drawn in front of the near plane");
        assert!(drawn < img.px.len(), "clipping should leave part of the frame empty");
    }

    /// Perspective-correct interpolation: on a card turned about Y, the half of
    /// the texture that is nearer the eye must cover more pixels. Linear
    /// interpolation in screen space would split the card exactly in half.
    #[test]
    fn texture_interpolation_is_perspective_correct() {
        let cam = Camera { focal: 24.0, ..Camera::default() };

        // Left half of the texture is red, right half is blue.
        let mut tex = Image::new(2, 1);
        tex.px[0] = [1.0, 0.0, 0.0, 1.0];
        tex.px[1] = [0.0, 0.0, 1.0, 1.0];

        // Turned so the +X edge swings away from the eye, putting the red half
        // nearer and the blue half further.
        let world = Mat4::translation(Vec3::new(0.0, 0.0, -6.0))
            * Mat4::rotation_y(45.0)
            * Mat4::scaling(Vec3::new(4.0, 4.0, 1.0));
        let card = CardInstance { texture: Some(Arc::new(tex)), ..CardInstance::plain(world) };
        let img = rasterise(&cam, &[card], &settings(200, 200, 2));

        // Count strongly red and strongly blue pixels on the middle row.
        let y = 100;
        let mut red = 0;
        let mut blue = 0;
        for x in 0..200 {
            let p = at(&img, x, y);
            if p[3] < 0.5 {
                continue;
            }
            if p[0] > 0.5 && p[2] < 0.5 {
                red += 1;
            } else if p[2] > 0.5 && p[0] < 0.5 {
                blue += 1;
            }
        }
        assert!(red > 0 && blue > 0, "both halves must be visible: {red} red, {blue} blue");
        // The near half of the texture occupies more of the frame. Anything near
        // an even split means the interpolation is not perspective correct.
        let ratio = red as f32 / blue as f32;
        assert!(ratio > 1.3, "near half should dominate: {red} vs {blue} (ratio {ratio})");
    }

    /// Orthographic projection keeps a card the same size at any distance.
    #[test]
    fn orthographic_cards_do_not_shrink() {
        let cam = Camera { projection: Projection::Orthographic, ..Camera::default() };
        let mut counts = Vec::new();
        for d in [5.0f32, 20.0] {
            let card = framing_card(&cam, d, 1.0, None);
            let img = rasterise(&cam, &[card], &settings(64, 64, 1));
            counts.push(img.px.iter().filter(|p| p[3] > 0.5).count());
        }
        assert_eq!(counts[0], counts[1], "ortho size must not depend on distance");
    }

    /// Opacity multiplies a premultiplied colour, so it scales alpha and colour
    /// together.
    #[test]
    fn opacity_scales_a_premultiplied_card() {
        let cam = Camera::default();
        let mut card = framing_card(&cam, 10.0, 1.0, Some(solid(2, 2, [1.0, 1.0, 1.0, 1.0])));
        card.opacity = 0.25;
        let img = rasterise(&cam, &[card], &settings(32, 32, 1));
        let c = at(&img, 16, 16);
        assert!(close(c[0], 0.25, 1e-4), "{c:?}");
        assert!(close(c[3], 0.25, 1e-4), "{c:?}");
    }

    #[test]
    fn zero_opacity_cards_are_skipped() {
        let cam = Camera::default();
        let mut card = framing_card(&cam, 10.0, 1.0, None);
        card.opacity = 0.0;
        let img = rasterise(&cam, &[card], &settings(16, 16, 1));
        assert!(img.px.iter().all(|p| p[3] == 0.0));
    }

    /// Supersampling must produce intermediate coverage on a diagonal edge.
    /// Without it, every pixel is either fully covered or empty.
    #[test]
    fn supersampling_adds_partial_coverage() {
        let cam = Camera::default();
        let world = Mat4::translation(Vec3::new(0.0, 0.0, -10.0))
            * Mat4::rotation_z(30.0)
            * Mat4::scaling(Vec3::new(6.0, 6.0, 1.0));
        let card = CardInstance::plain(world);

        let partial = |samples: u32| {
            let img = rasterise(&cam, &[card.clone()], &settings(64, 64, samples));
            img.px.iter().filter(|p| p[3] > 0.02 && p[3] < 0.98).count()
        };
        let aliased = partial(1);
        let smooth = partial(4);
        assert!(
            smooth > aliased * 2,
            "4×4 supersampling should add far more partial pixels: {aliased} -> {smooth}"
        );
    }

    #[test]
    fn translucent_cards_are_sorted_against_the_volume_front() {
        let front = VolumeFront {
            parent: Mat4::IDENTITY,
            translation: [0.0; 3],
            voxel_size: [1.0; 3],
            bounds_min: [-1.0; 3],
            bounds_max: [1.0; 3],
        };
        let eye = Vec3::new(0.0, 0.0, 10.0);
        let fronts = [front];
        // A particle at z = 5 sits in front of the box (front face at z = 1).
        assert!(card_in_front_of_volumes(eye, Vec3::new(0.0, 0.0, 5.0), &fronts));
        // A particle inside or behind the box is drawn before the volume.
        assert!(!card_in_front_of_volumes(eye, Vec3::new(0.0, 0.0, 0.0), &fronts));
        assert!(!card_in_front_of_volumes(eye, Vec3::new(0.0, 0.0, -5.0), &fronts));
        // No volumes: nothing is held back.
        assert!(!card_in_front_of_volumes(eye, Vec3::new(0.0, 0.0, 5.0), &[]));

        // A translucent card flagged as front stays out of the base pass and
        // is composited over the volume result afterwards.
        let cam = Camera::default();
        let mut card = framing_card(&cam, 10.0, 1.0, Some(solid(2, 2, [1.0, 1.0, 1.0, 1.0])));
        card.depth_write = false;
        card.opacity = 0.5;
        card.tint = [1.0, 0.0, 0.0];
        let base = rasterise_projected_base(
            &cam,
            &[card.clone()],
            &[],
            &[],
            &[],
            &settings(16, 16, 1),
            &[true],
        );
        assert_eq!(
            base.image.px[8 * 16 + 8],
            [0.0; 4],
            "a front card must stay out of the base pass"
        );
        let volume_over = Image::filled(16, 16, [0.0, 0.0, 0.5, 1.0]);
        let out = base.overlay_front_cards(&[card], &[true], volume_over);
        let centre = out.px[8 * 16 + 8];
        assert!(
            close(centre[0], 0.5, 1e-3) && close(centre[2], 0.25, 1e-3) && close(centre[3], 1.0, 1e-3),
            "front card must composite over the volume: {centre:?}"
        );
    }

    /// The texture origin is the bottom-left of the card, so a marker in the
    /// texture's bottom-left corner must land at the card's bottom-left.
    #[test]
    fn texture_origin_is_bottom_left() {
        let cam = Camera::default();
        // 4×4 texture: only the bottom-left 2×2 block is opaque red. A block
        // rather than a single texel, so the sample points land well inside it
        // instead of bilinearly blending with the transparent neighbours.
        let mut tex = Image::new(4, 4);
        for y in [2usize, 3] {
            for x in [0usize, 1] {
                tex.px[y * 4 + x] = [1.0, 0.0, 0.0, 1.0];
            }
        }
        let card = framing_card(&cam, 10.0, 1.0, Some(Arc::new(tex)));
        let img = rasterise(&cam, &[card], &settings(64, 64, 1));

        // Bottom-left quadrant of the image.
        let bl = at(&img, 16, 48);
        assert!(close(bl[0], 1.0, 1e-3) && close(bl[3], 1.0, 1e-3), "bottom-left: {bl:?}");
        // Every other quadrant is transparent.
        for (x, y) in [(16, 16), (48, 16), (48, 48)] {
            let p = at(&img, x, y);
            assert!(p[3] < 0.01, "({x},{y}) should be empty: {p:?}");
        }
    }

    /// Bilinear sampling must land exactly on a texel centre and blend between
    /// texels halfway.
    #[test]
    fn bilinear_sampling_is_centred_on_texels() {
        let mut img = Image::new(2, 1);
        img.px[0] = [0.0, 0.0, 0.0, 1.0];
        img.px[1] = [1.0, 1.0, 1.0, 1.0];

        // Centre of the left texel.
        let a = sample_uv(&img, 0.25, 0.5);
        assert!(close(a[0], 0.0, 1e-5), "{a:?}");
        // Centre of the right texel.
        let b = sample_uv(&img, 0.75, 0.5);
        assert!(close(b[0], 1.0, 1e-5), "{b:?}");
        // Halfway between them.
        let m = sample_uv(&img, 0.5, 0.5);
        assert!(close(m[0], 0.5, 1e-5), "{m:?}");
        // Outside clamps to the edge.
        assert!(close(sample_uv(&img, -2.0, 0.5)[0], 0.0, 1e-5));
        assert!(close(sample_uv(&img, 3.0, 0.5)[0], 1.0, 1e-5));
        // A non-finite coordinate must not panic.
        assert_eq!(sample_uv(&img, f32::NAN, 0.5), [0.0; 4]);
    }

    /// Cards must be independent: two disjoint cards both survive.
    #[test]
    fn disjoint_cards_are_all_drawn() {
        let cam = Camera::default();
        let left = Mat4::translation(Vec3::new(-3.0, 0.0, -10.0)) * Mat4::scaling(Vec3::new(2.0, 2.0, 1.0));
        let right = Mat4::translation(Vec3::new(3.0, 0.0, -10.0)) * Mat4::scaling(Vec3::new(2.0, 2.0, 1.0));
        let img = rasterise(
            &cam,
            &[CardInstance::plain(left), CardInstance::plain(right)],
            &settings(200, 100, 1),
        );
        // Cards at x = ±3 with a half-width of 1 span world x [-4, -2] and
        // [2, 4]; at this lens the frame spans [-3.6, 3.6], so each card is
        // clipped by the frame edge and only its inner part is on screen.
        let l = at(&img, 20, 50);
        let r = at(&img, 180, 50);
        assert!(close(l[3], 1.0, 1e-4), "left card missing: {l:?}");
        assert!(close(r[3], 1.0, 1e-4), "right card missing: {r:?}");
        assert!(at(&img, 100, 50)[3] < 0.05, "gap between cards should be empty");
    }

    fn lit_quad() -> MeshInstance {
        let mut mesh = Mesh::default();
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            mesh.vertices.push(super::super::mesh::MeshVertex {
                position: Vec3::new(x, y, 0.0),
                normal: Vec3::Z,
                uv: [(x + 1.0) * 0.5, (y + 1.0) * 0.5],
            });
        }
        mesh.indices = vec![0, 1, 2, 0, 2, 3];
        MeshInstance {
            world: Mat4::IDENTITY,
            mesh: Arc::new(mesh),
            material: PbrMaterial::default(),
            node: 10,
            name: "Receiver".into(),
        }
    }

    #[test]
    fn hdri_light_samples_use_preintegrated_irradiance() {
        let mut image = Image::new(4, 2);
        for pixel in &mut image.px {
            *pixel = [0.25, 0.5, 1.0, 1.0];
        }
        let mut light = direct_light(false);
        light.kind = LightKind::Hdri;
        light.intensity = 2.0;
        light.colour = [1.0, 1.0, 1.0];
        light.hdri_map = Some(Arc::new(HdriMap::from_image(image)));

        let samples = light_samples(&light, Vec3::ZERO, Vec3::Y);
        assert_eq!(samples.len(), 1);
        assert!(close(samples[0].colour[0], 0.5, 1e-5), "{:?}", samples[0].colour);
        assert!(close(samples[0].colour[1], 1.0, 1e-5), "{:?}", samples[0].colour);
        assert!(close(samples[0].colour[2], 2.0, 1e-5), "{:?}", samples[0].colour);
        assert!(!samples[0].distance.is_finite());

        light.hdri_map = None;
        assert!(light_samples(&light, Vec3::ZERO, Vec3::Y).is_empty());
    }

    #[test]
    fn hdri_light_illuminates_a_diffuse_surface() {
        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(64, 64, 1);
        let unlit = rasterise_scene(&cam, &[], &[lit_quad()], &[], &set);

        let mut image = Image::new(4, 2);
        for pixel in &mut image.px {
            *pixel = [0.5, 0.5, 0.5, 1.0];
        }
        let mut light = direct_light(false);
        light.kind = LightKind::Hdri;
        light.intensity = 2.0;
        light.hdri_map = Some(Arc::new(HdriMap::from_image(image)));
        let lit = rasterise_scene(&cam, &[], &[lit_quad()], &[light], &set);

        let a = at(&unlit, 32, 32);
        let b = at(&lit, 32, 32);
        assert!(b[0] > a[0] + 0.5, "HDRI should brighten the quad: {a:?} -> {b:?}");
        assert!(close(b[0], b[1], 1e-5), "uniform HDRI must stay neutral");
    }

    #[test]
    fn hdri_reflections_follow_the_specular_control() {
        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(64, 64, 1);
        let mut image = Image::new(4, 2);
        for pixel in &mut image.px {
            *pixel = [4.0, 4.0, 4.0, 1.0];
        }
        let mut light = direct_light(false);
        light.kind = LightKind::Hdri;
        light.intensity = 1.0;
        light.hdri_map = Some(Arc::new(HdriMap::from_image(image)));

        let mut metal = lit_quad();
        metal.material.metallic = 1.0;
        metal.material.roughness = 0.1;
        light.hdri_specular = 0.0;
        let plain = rasterise_scene(&cam, &[], &[metal.clone()], &[light.clone()], &set);
        light.hdri_specular = 1.0;
        let reflected = rasterise_scene(&cam, &[], &[metal], &[light], &set);
        assert!(
            at(&reflected, 32, 32)[0] > at(&plain, 32, 32)[0] + 1.0,
            "a metal should pick up the environment reflection: {:?} -> {:?}",
            at(&plain, 32, 32),
            at(&reflected, 32, 32),
        );
    }

    #[test]
    fn hdri_ao_darkens_the_environment_hemisphere() {
        let mut light = direct_light(false);
        light.kind = LightKind::Hdri;
        light.hdri_ao_strength = 0.5;
        light.hdri_ao_samples = 16;
        light.hdri_ao_radius = 4.0;
        light.shadow_bias = 0.01;
        let wall = Occluder {
            node: 11,
            triangles: vec![
                [
                    Vec3::new(-2.0, -2.0, 0.4),
                    Vec3::new(2.0, -2.0, 0.4),
                    Vec3::new(2.0, 2.0, 0.4),
                ],
                [
                    Vec3::new(-2.0, -2.0, 0.4),
                    Vec3::new(2.0, 2.0, 0.4),
                    Vec3::new(-2.0, 2.0, 0.4),
                ],
            ],
        };
        let blocked = hdri_ambient_occlusion(
            &light, Vec3::ZERO, Vec3::Z, 10, &[wall.clone()], 40, 40,
        );
        assert!(blocked < 0.75, "a nearby ceiling should occlude the hemisphere: {blocked}");

        light.hdri_ao_strength = 0.0;
        let off = hdri_ambient_occlusion(&light, Vec3::ZERO, Vec3::Z, 10, &[wall], 40, 40);
        assert!(close(off, 1.0, 1e-6), "AO at zero strength must be a no-op");
    }

    #[test]
    fn height_displacement_moves_mesh_vertices() {
        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(64, 64, 1);
        let flat = rasterise_scene(&cam, &[], &[lit_quad()], &[], &set);
        let flat_pixels = flat.px.iter().filter(|p| p[3] > 0.5).count();

        let mut displaced = lit_quad();
        displaced.material.displacement = Some(Displacement {
            scale: 1.5,
            midlevel: 0.5,
            direction: DisplacementDirection::Z,
            height_texture: Some(Arc::new(Image::filled(2, 2, [1.0, 1.0, 1.0, 1.0]))),
        });
        let img = rasterise_scene(&cam, &[], &[displaced], &[], &set);
        let moved_pixels = img.px.iter().filter(|p| p[3] > 0.5).count();
        assert!(
            moved_pixels > flat_pixels + 40,
            "white Height should push the quad towards the camera: flat={flat_pixels}, moved={moved_pixels}"
        );
    }

    #[test]
    fn imported_meshes_are_shaded_by_scene_lights() {
        use crate::engine::scene::compile::{CompiledLight, LightKind};
        use crate::model::NodeId;

        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(64, 64, 1);
        let unlit = rasterise_scene(&cam, &[], &[lit_quad()], &[], &set);
        let light = CompiledLight {
            node: 1 as NodeId,
            name: "Key".into(),
            kind: LightKind::Point,
            colour: [1.0, 1.0, 1.0],
            intensity: 4.0,
            range: 20.0,
            world: Mat4::translation(Vec3::new(0.0, 0.0, 3.0)),
            area_width: 2.0,
            area_height: 2.0,
            area_samples: 4,
            spot_angle: 35.0,
            spot_penumbra: 0.25,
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
            shadow_bias: 0.01,
            self_shadow: true,
            link_mode: LightLinkMode::All,
            link_targets: Vec::new(),
        };
        let lit = rasterise_scene(&cam, &[], &[lit_quad()], &[light], &set);
        let a = at(&unlit, 32, 32);
        let b = at(&lit, 32, 32);
        assert!(close(a[3], 1.0, 1e-4), "the quad should cover the centre");
        assert!(b[0] > a[0] + 0.1, "a point light should brighten the quad: {a:?} -> {b:?}");
    }

    fn direct_light(cast_shadow: bool) -> CompiledLight {
        CompiledLight {
            node: 1 as NodeId,
            name: "Sun".into(),
            kind: LightKind::Direct,
            colour: [1.0, 1.0, 1.0],
            intensity: 4.0,
            range: 20.0,
            world: Mat4::rotation_y(45.0),
            area_width: 2.0,
            area_height: 2.0,
            area_samples: 4,
            spot_angle: 35.0,
            spot_penumbra: 0.25,
            hdri_path: String::new(),
            hdri_rotation: 0.0,
            hdri_samples: 32,
            hdri_specular: 1.0,
            hdri_ao_strength: 0.5,
            hdri_ao_samples: 8,
            hdri_ao_radius: 5.0,
            hdri_map: None,
            cast_shadow,
            shadow_softness: 0.0,
            shadow_bias: 0.01,
            self_shadow: true,
            link_mode: LightLinkMode::All,
            link_targets: Vec::new(),
        }
    }

    fn side_wall() -> MeshInstance {
        let mut mesh = Mesh::default();
        for (y, z) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            mesh.vertices.push(super::super::mesh::MeshVertex {
                position: Vec3::new(0.5, y, z),
                normal: Vec3::X,
                uv: [(y + 1.0) * 0.5, (z + 1.0) * 0.5],
            });
        }
        mesh.indices = vec![0, 1, 2, 0, 2, 3];
        MeshInstance {
            world: Mat4::IDENTITY,
            mesh: Arc::new(mesh),
            material: PbrMaterial::default(),
            node: 11,
            name: "Blocker".into(),
        }
    }

    #[test]
    fn shadows_darken_a_surface_behind_an_occluder() {
        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(64, 64, 1);
        let receiver = lit_quad();
        let open = rasterise_scene(&cam, &[], &[receiver.clone()], &[direct_light(true)], &set);
        let blocked = rasterise_scene(
            &cam,
            &[],
            &[receiver, side_wall()],
            &[direct_light(true)],
            &set,
        );
        let a = at(&open, 32, 32);
        let b = at(&blocked, 32, 32);
        assert!(a[0] > 0.1, "the centre should be lit without an occluder: {a:?}");
        assert!(
            b[0] < a[0] * 0.5,
            "the side wall should cast a shadow on the centre: {a:?} -> {b:?}"
        );
    }

    #[test]
    fn soft_shadows_have_a_fractional_penumbra() {
        let mut light = direct_light(true);
        light.shadow_softness = 60.0;
        let world = Vec3::ZERO;
        let normal = Vec3::Z;
        let sample = light_samples(&light, world, normal).remove(0);

        // A half-plane wall: the central ray is blocked, but part of the wide
        // jitter cone passes above or beside it.
        let occluder = Occluder {
            node: 11,
            triangles: vec![
                [
                    Vec3::new(0.5, -1.0, 0.0),
                    Vec3::new(0.5, 1.0, 0.0),
                    Vec3::new(0.5, 1.0, 1.0),
                ],
                [
                    Vec3::new(0.5, -1.0, 0.0),
                    Vec3::new(0.5, 1.0, 1.0),
                    Vec3::new(0.5, -1.0, 1.0),
                ],
            ],
        };
        let mut fully_blocked = false;
        let mut fully_lit = false;
        let mut partial = false;
        for py in 0..16 {
            for px in 0..16 {
                let v = shadow_visibility(&light, &sample, world, normal, 10, &[occluder.clone()], px, py);
                fully_blocked |= close(v, 0.0, 1e-6);
                fully_lit |= close(v, 1.0, 1e-6);
                partial |= v > 0.0 && v < 1.0;
            }
        }
        assert!(fully_blocked, "some taps should stay behind the wall");
        assert!(fully_lit, "some taps should escape around the wall");
        assert!(partial, "the jittered taps should produce a partial penumbra");
    }

    #[test]
    fn self_shadow_darkens_a_surface_under_its_own_roof() {
        let mesh = crate::engine::scene::primitives::shelter();
        let triangles = mesh
            .indices
            .chunks_exact(3)
            .map(|tri| {
                [
                    mesh.vertices[tri[0] as usize].position,
                    mesh.vertices[tri[1] as usize].position,
                    mesh.vertices[tri[2] as usize].position,
                ]
            })
            .collect();
        let occluder = Occluder { node: 10, triangles };
        let mut light = direct_light(true);
        light.world = Mat4::rotation_x(-90.0); // direct light along +Y
        let world = Vec3::new(0.5, 0.1, 0.0);
        let normal = Vec3::Y;
        let sample = light_samples(&light, world, normal).remove(0);
        assert!(sample.direction.dot(normal) > 0.99, "the floor should face the light");

        light.self_shadow = false;
        let without = shadow_visibility(&light, &sample, world, normal, 10, &[occluder.clone()], 12, 12);
        light.self_shadow = true;
        let with = shadow_visibility(&light, &sample, world, normal, 10, &[occluder], 12, 12);

        assert!((without - 1.0).abs() < 1e-6, "own triangles must be skipped: {without}");
        assert!(with < 0.1, "the roof should shadow the same mesh's floor: {with}");
    }

    #[test]
    fn light_linking_can_exclude_a_mesh() {
        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(64, 64, 1);
        let mut light = direct_light(false);
        light.link_mode = LightLinkMode::Exclude;
        light.link_targets = vec!["Receiver".into()];
        let excluded = rasterise_scene(&cam, &[], &[lit_quad()], &[light], &set);
        let unlit = rasterise_scene(&cam, &[], &[lit_quad()], &[], &set);
        assert!(close(at(&excluded, 32, 32)[0], at(&unlit, 32, 32)[0], 1e-5));
    }

    #[test]
    fn area_light_samples_illuminate_without_changing_quality_brightness() {
        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(64, 64, 1);
        let mut area = direct_light(false);
        area.kind = LightKind::Planar;
        area.world = Mat4::translation(Vec3::new(0.0, 0.0, 2.0));
        area.area_samples = 4;
        let four = rasterise_scene(&cam, &[], &[lit_quad()], &[area.clone()], &set);
        area.area_samples = 16;
        let sixteen = rasterise_scene(&cam, &[], &[lit_quad()], &[area], &set);
        let a = at(&four, 32, 32);
        let b = at(&sixteen, 32, 32);
        assert!(a[0] > 0.05, "the area light should illuminate the quad: {a:?}");
        assert!(close(a[0], b[0], 0.02), "sample count must not change brightness: {a:?} -> {b:?}");
    }

    #[test]
    fn spot_light_illuminates_only_its_cone() {
        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(64, 64, 1);
        let mut spot = direct_light(false);
        spot.kind = LightKind::Spot;
        spot.spot_angle = 25.0;
        spot.spot_penumbra = 0.1;
        spot.world = Mat4::translation(Vec3::new(0.0, 0.0, 3.0));
        let inside = rasterise_scene(&cam, &[], &[lit_quad()], &[spot.clone()], &set);

        spot.world = Mat4::translation(Vec3::new(0.0, 0.0, 3.0)) * Mat4::rotation_y(180.0);
        let outside = rasterise_scene(&cam, &[], &[lit_quad()], &[spot], &set);

        let a = at(&inside, 32, 32);
        let b = at(&outside, 32, 32);
        assert!(a[0] > 0.1, "a spot aimed at the quad should illuminate it: {a:?}");
        assert!(b[0] < a[0] * 0.25, "the same spot turned away should not: {a:?} -> {b:?}");
    }

    #[test]
    fn meshes_depth_test_against_cards() {
        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(64, 64, 1);
        // A card in front of the mesh must win the depth test even though
        // meshes are drawn first.
        let front = CardInstance::plain(Mat4::translation(Vec3::new(0.0, 0.0, 2.0)));
        let img = rasterise_scene(&cam, &[front], &[lit_quad()], &[], &set);
        let p = at(&img, 32, 32);
        assert!(close(p[0], 1.0, 1e-3), "the front card should occlude the mesh: {p:?}");
    }

    fn two_tone_plate() -> Arc<Image> {
        Arc::new(Image {
            w: 2,
            h: 1,
            px: vec![[1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]],
            channels: Default::default(),
            alpha_state: crate::engine::AlphaState::Premultiplied,
            windows: None,
            deep: None,
        })
    }

    #[test]
    fn projector_maps_a_plate_onto_a_card() {
        let cam = Camera::default();
        let aspect = 16.0 / 9.0;
        let set = settings(64, 36, 1);
        let card = framing_card(&cam, 5.0, aspect, None);
        let projector = ProjectorInstance::new(Camera::default(), Some(two_tone_plate()), 1.0);

        let img = rasterise_projected(&cam, &[card], &[], &[], &[projector], &set);
        let left = at(&img, 8, 18);
        let right = at(&img, 55, 18);
        assert!(left[0] > 0.95 && left[2] < 0.05, "left half should receive red: {left:?}");
        assert!(right[2] > 0.95 && right[0] < 0.05, "right half should receive blue: {right:?}");
    }

    #[test]
    fn depth_output_reports_opaque_distance_and_ignores_empty_space() {
        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(32, 32, 2);
        let card = CardInstance::plain(Mat4::IDENTITY);
        let (image, depth) = rasterise_projected_with_depth(&cam, &[card], &[], &[], &[], &set);
        assert_eq!((image.w, image.h), (32, 32));
        assert_eq!(depth.len(), 32 * 32);
        let centre = depth[16 * 32 + 16];
        assert!((centre - 5.0).abs() < 0.05, "card at z=0 seen from z=5 is 5 units away, got {centre}");
        assert_eq!(depth[0], f32::INFINITY, "the corner sees only background");
        // A card with depth_write disabled (translucent particle) must not occlude.
        let mut particle = CardInstance::plain(Mat4::IDENTITY);
        particle.depth_write = false;
        let (_, open) = rasterise_projected_with_depth(&cam, &[particle], &[], &[], &[], &set);
        assert!(open.iter().all(|d| !d.is_finite()), "depth_write=false cards must not occlude");
    }

    #[test]
    fn projector_opacity_blends_over_lit_meshes() {
        let cam = Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() };
        let set = settings(64, 64, 1);
        let plate = Arc::new(Image::filled(2, 2, [1.0, 0.0, 0.0, 1.0]));
        let projector = ProjectorInstance::new(
            Camera { translate: Vec3::new(0.0, 0.0, 5.0), ..Camera::default() },
            Some(plate),
            0.5,
        );
        let img = rasterise_projected(&cam, &[], &[lit_quad()], &[], &[projector], &set);
        let p = at(&img, 32, 32);
        assert!(
            p[0] > 0.4 && p[0] < 0.9 && close(p[3], 1.0, 1e-3),
            "a half-strength plate should blend over the lit mesh: {p:?}"
        );
    }
}
