//! Vector text to triangle mesh.
//!
//! Blender's text object is a curve built from FreeType glyph outlines. Noda's
//! renderer is triangle based, so this module turns the same outlines into a
//! real mesh: flatten each contour, triangulate the front/back caps with holes,
//! then bridge the contours into extruded side walls. The result is an ordinary
//! [`Mesh`], so it goes through the same lighting, material and picking paths
//! as an imported 3D model.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use earcut::Earcut;
use ttf_parser::{Face, GlyphId, OutlineBuilder};

use super::math::Vec3;
use super::mesh::{Mesh, MeshVertex};
use crate::engine::fonts;

/// One closed contour of a glyph, in world units.
type Ring = Vec<[f32; 2]>;
/// Every contour of one glyph, or one underline bar. Holes sit alongside the
/// outlines here; the containment depth sorts them out.
type Shape = Vec<Ring>;

const MAX_CACHE_ENTRIES: usize = 64;
const MAX_CURVE_STEPS: usize = 24;
const MIN_CURVE_STEPS: usize = 2;

/// Everything that changes the generated glyph geometry. The renderer keeps a
/// small per-thread cache keyed by this value, so scrubbing a static title does
/// not rebuild its mesh on every frame.
#[derive(Clone, Debug, PartialEq)]
pub struct TextMeshStyle {
    pub body: String,
    pub font: String,
    pub size: f32,
    pub resolution: f32,
    pub spacing: f32,
    pub line_spacing: f32,
    pub shear: f32,
    pub align: usize,
    pub extrude: f32,
    pub bevel: f32,
    pub bold: bool,
    pub underline: bool,
}

impl TextMeshStyle {
    fn cache_key(&self) -> u64 {
        let mut hash = DefaultHasher::new();
        self.body.hash(&mut hash);
        self.font.hash(&mut hash);
        for value in [
            self.size,
            self.resolution,
            self.spacing,
            self.line_spacing,
            self.shear,
            self.extrude,
            self.bevel,
        ] {
            value.to_bits().hash(&mut hash);
        }
        self.align.hash(&mut hash);
        self.bold.hash(&mut hash);
        self.underline.hash(&mut hash);
        hash.finish()
    }
}

thread_local! {
    static MESH_CACHE: RefCell<HashMap<u64, Arc<Mesh>>> = RefCell::new(HashMap::new());
}

/// Build (or reuse) the mesh for one Text 3D style.
pub fn build(style: &TextMeshStyle) -> Option<Arc<Mesh>> {
    if style.body.trim().is_empty() {
        return None;
    }
    let key = style.cache_key();
    if let Some(mesh) = MESH_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Some(mesh);
    }
    let mesh = Arc::new(build_uncached(style)?);
    MESH_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, mesh.clone());
    });
    Some(mesh)
}

fn build_uncached(style: &TextMeshStyle) -> Option<Mesh> {
    let (bytes, collection_index) = fonts::bytes_for(&style.font)?;
    let face = Face::parse(&bytes, collection_index).ok()?;
    let units = face.units_per_em() as f32;
    if units <= 0.0 {
        return None;
    }

    let size = style.size.max(0.01);
    let resolution = style.resolution.clamp(8.0, 256.0);
    let scale = size / units;
    let tolerance = (0.30 * units / (resolution * size)).clamp(0.5, 64.0);
    let shear = style.shear.clamp(-60.0, 60.0).to_radians().tan();
    let spacing = style.spacing * size;
    let line_height = ((face.ascender() as f32 - face.descender() as f32
        + face.line_gap() as f32)
        * scale
        + style.line_spacing * size)
        .max(size * 0.5);
    let lines: Vec<&str> = style.body.lines().collect();
    let line_count = lines.len().max(1);
    let first_baseline = (line_count.saturating_sub(1) as f32) * line_height * 0.5;
    let extrude = style.extrude.max(0.0);
    let bevel = style.bevel.max(0.0).min(extrude * 0.45).min(size * 0.15);
    let bold = if style.bold {
        (size * 0.018).max(scale * 0.75)
    } else {
        0.0
    };

    let mut builder = MeshBuilder::default();

    // Lay every line out before placing anything: the block is centred on the
    // node origin, so the widest line has to be known first. Align then
    // distributes the shorter lines inside that block, which keeps the object
    // on its own pivot whatever the paragraph setting — the same thing the
    // historical text plate did.
    let laid: Vec<(Vec<LaidGlyph>, f32)> = lines
        .iter()
        .map(|line| {
            let mut previous_glyph = None;
            let glyphs = layout_line(&face, line, scale, &mut previous_glyph);
            let width = (glyphs
                .iter()
                .map(|g| g.advance + g.kern + spacing)
                .sum::<f32>()
                - spacing)
                .max(0.0);
            (glyphs, width)
        })
        .collect();
    let block_width = laid.iter().map(|(_, w)| *w).fold(0.0_f32, f32::max);
    let block_left = -block_width * 0.5;
    // Centre the block's em box vertically as well, so a title sits on the
    // origin instead of hanging above its baseline.
    let ascender = face.ascender() as f32 * scale;
    let descender = face.descender() as f32 * scale;
    let block_top = first_baseline + ascender;
    let block_bottom =
        first_baseline - (line_count.saturating_sub(1) as f32) * line_height + descender;
    let vertical_shift = -(block_top + block_bottom) * 0.5;

    // Collect the world-space rings of every glyph and every underline bar
    // first. Nothing is extruded yet: the automatic UV frame has to cover the
    // whole block, so the extents must be known before the first triangle.
    let mut shapes: Vec<Shape> = Vec::new();
    for (line_index, (glyphs, width)) in laid.into_iter().enumerate() {
        let start_x = block_left
            + match style.align {
                1 => (block_width - width) * 0.5,
                2 => block_width - width,
                _ => 0.0,
            };
        let baseline = first_baseline - line_index as f32 * line_height + vertical_shift;
        let mut cursor = start_x;

        for glyph in glyphs {
            cursor += glyph.kern;
            let mut capture = OutlineCapture::new(tolerance);
            if face.outline_glyph(glyph.id, &mut capture).is_some() {
                let contours = capture.finish();
                if !contours.is_empty() {
                    let mut world = Vec::with_capacity(contours.len());
                    for contour in contours {
                        let points: Vec<[f32; 2]> = contour
                            .into_iter()
                            .map(|p| {
                                let y = p[1] * scale;
                                [cursor + p[0] * scale - shear * y, baseline + y]
                            })
                            .collect();
                        if points.len() >= 3 {
                            world.push(points);
                        }
                    }
                    if !world.is_empty() {
                        shapes.push(world);
                    }
                }
            }
            cursor += glyph.advance + spacing;
        }

        if style.underline && width > 0.0 {
            let thickness = (size * 0.05).max(scale * 1.5);
            let top = baseline - size * 0.08;
            let bottom = top - thickness;
            let mut points = vec![
                [start_x, bottom],
                [start_x + width, bottom],
                [start_x + width, top],
                [start_x, top],
            ];
            for point in &mut points {
                point[0] -= shear * (point[1] - baseline);
            }
            shapes.push(vec![points]);
        }
    }

    // Automatic UVs: one planar frame across the whole block, so a plate spans
    // the title instead of restarting on every glyph. The margin absorbs the
    // bold offset, which grows the outlines after this measurement.
    let Some(frame) = UvFrame::new(&shapes, extrude, bold) else {
        return None;
    };
    for shape in &shapes {
        extrude_contours(&mut builder, shape, extrude, bevel, bold, &frame);
    }

    if builder.indices.is_empty() {
        return None;
    }
    Some(Mesh {
        name: "Text3D".into(),
        vertices: builder.vertices,
        indices: builder.indices,
    })
}

/// The single planar frame the whole text block is mapped into. Caps read it
/// directly; side walls read a box projection of it so a plate keeps its scale
/// around the edge.
struct UvFrame {
    min: [f32; 2],
    span: [f32; 2],
    depth: f32,
}

impl UvFrame {
    fn new(shapes: &[Shape], depth: f32, margin: f32) -> Option<Self> {
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for point in shapes.iter().flatten().flatten() {
            min[0] = min[0].min(point[0]);
            min[1] = min[1].min(point[1]);
            max[0] = max[0].max(point[0]);
            max[1] = max[1].max(point[1]);
        }
        if !min[0].is_finite() || !min[1].is_finite() {
            return None;
        }
        min = [min[0] - margin, min[1] - margin];
        max = [max[0] + margin, max[1] + margin];
        Some(Self {
            min,
            span: [
                (max[0] - min[0]).max(1.0e-5),
                (max[1] - min[1]).max(1.0e-5),
            ],
            depth: depth.max(1.0e-5),
        })
    }

    fn cap(&self, point: [f32; 2]) -> [f32; 2] {
        [
            (point[0] - self.min[0]) / self.span[0],
            (point[1] - self.min[1]) / self.span[1],
        ]
    }

    /// The two axes a wall is least aligned with carry U and V, so a vertical
    /// stem does not smear the plate into a single stripe. V runs from the back
    /// cap (0) to the front cap (1), which is what makes a bevel read as a
    /// rounded shoulder in the texture.
    fn wall(&self, point: [f32; 2], z: f32, outward: [f32; 2]) -> [f32; 2] {
        let u = if outward[0].abs() >= outward[1].abs() {
            (point[1] - self.min[1]) / self.span[1]
        } else {
            (point[0] - self.min[0]) / self.span[0]
        };
        [u, 1.0 + z / self.depth]
    }
}

struct LaidGlyph {
    id: GlyphId,
    advance: f32,
    kern: f32,
}

fn layout_line(
    face: &Face<'_>,
    line: &str,
    scale: f32,
    previous_glyph: &mut Option<GlyphId>,
) -> Vec<LaidGlyph> {
    let mut glyphs = Vec::new();
    for ch in line.chars() {
        let Some(id) = face.glyph_index(ch) else {
            continue;
        };
        // Kerning lives in the optional `kern` table, which can hold several
        // subtables; the first one that answers wins. A font without kerning
        // simply returns zero and lays out on plain advances.
        let kern = previous_glyph
            .and_then(|prev| {
                let kern = face.tables().kern?;
                kern.subtables
                    .into_iter()
                    .find_map(|subtable| subtable.glyphs_kerning(prev, id))
            })
            .unwrap_or(0) as f32
            * scale;
        let advance = face.glyph_hor_advance(id).unwrap_or(face.units_per_em() / 2) as f32 * scale;
        glyphs.push(LaidGlyph { id, advance, kern });
        *previous_glyph = Some(id);
    }
    glyphs
}

struct OutlineCapture {
    contours: Vec<Vec<[f32; 2]>>,
    current: Vec<[f32; 2]>,
    tolerance: f32,
}

impl OutlineCapture {
    fn new(tolerance: f32) -> Self {
        Self {
            contours: Vec::new(),
            current: Vec::new(),
            tolerance: tolerance.max(0.1),
        }
    }

    fn finish_contour(&mut self) {
        if self.current.len() >= 3 {
            self.contours.push(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
    }

    fn finish(mut self) -> Vec<Vec<[f32; 2]>> {
        self.finish_contour();
        self.contours
    }

    fn push(&mut self, point: [f32; 2]) {
        if self.current.last().map_or(true, |last| {
            (last[0] - point[0]).abs() > 1.0e-5 || (last[1] - point[1]).abs() > 1.0e-5
        }) {
            self.current.push(point);
        }
    }
}

impl OutlineBuilder for OutlineCapture {
    fn move_to(&mut self, x: f32, y: f32) {
        self.finish_contour();
        self.push([x, y]);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.push([x, y]);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let Some(start) = self.current.last().copied() else {
            self.push([x, y]);
            return;
        };
        let steps = curve_steps(
            distance(start, [x1, y1]) + distance([x1, y1], [x, y]),
            self.tolerance,
        );
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let mt = 1.0 - t;
            self.push([
                mt * mt * start[0] + 2.0 * mt * t * x1 + t * t * x,
                mt * mt * start[1] + 2.0 * mt * t * y1 + t * t * y,
            ]);
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let Some(start) = self.current.last().copied() else {
            self.push([x, y]);
            return;
        };
        let steps = curve_steps(
            distance(start, [x1, y1])
                + distance([x1, y1], [x2, y2])
                + distance([x2, y2], [x, y]),
            self.tolerance,
        );
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let mt = 1.0 - t;
            let a = mt * mt * mt;
            let b = 3.0 * mt * mt * t;
            let c = 3.0 * mt * t * t;
            let d = t * t * t;
            self.push([
                a * start[0] + b * x1 + c * x2 + d * x,
                a * start[1] + b * y1 + c * y2 + d * y,
            ]);
        }
    }

    fn close(&mut self) {
        self.finish_contour();
    }
}

fn curve_steps(length: f32, tolerance: f32) -> usize {
    ((length / tolerance.max(0.1)).sqrt().ceil() as usize)
        .clamp(MIN_CURVE_STEPS, MAX_CURVE_STEPS)
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
}

#[derive(Default)]
struct MeshBuilder {
    vertices: Vec<MeshVertex>,
    indices: Vec<u32>,
}

impl MeshBuilder {
    fn triangle(&mut self, points: [[f32; 2]; 3], z: f32, normal: Vec3, uv: [[f32; 2]; 3]) {
        let base = self.vertices.len() as u32;
        for i in 0..3 {
            self.vertices.push(MeshVertex {
                position: Vec3::new(points[i][0], points[i][1], z),
                normal,
                uv: uv[i],
            });
        }
        self.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    fn quad(
        &mut self,
        points: [[f32; 2]; 4],
        z: [f32; 4],
        uv: [[f32; 2]; 4],
        outward: [f32; 2],
    ) {
        let p0 = Vec3::new(points[0][0], points[0][1], z[0]);
        let p1 = Vec3::new(points[1][0], points[1][1], z[1]);
        let p2 = Vec3::new(points[2][0], points[2][1], z[2]);
        let p3 = Vec3::new(points[3][0], points[3][1], z[3]);
        let mut normal = (p1 - p0).cross(p2 - p0);
        if normal.length() < 1.0e-8 {
            normal = (p2 - p0).cross(p3 - p0);
        }
        if normal.length() < 1.0e-8 {
            return;
        }
        normal = normal.normalized();
        let order = if normal.x * outward[0] + normal.y * outward[1] < 0.0 {
            [0usize, 3, 2, 1]
        } else {
            [0usize, 1, 2, 3]
        };
        let base = self.vertices.len() as u32;
        for index in order {
            self.vertices.push(MeshVertex {
                position: [p0, p1, p2, p3][index],
                normal,
                uv: uv[index],
            });
        }
        self.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

fn extrude_contours(
    builder: &mut MeshBuilder,
    contours: &[Vec<[f32; 2]>],
    extrude: f32,
    bevel: f32,
    bold: f32,
    frame: &UvFrame,
) {
    let mut contours: Vec<Vec<[f32; 2]>> = contours
        .iter()
        .filter(|ring| ring.len() >= 3 && signed_area(ring).abs() > 1.0e-6)
        .cloned()
        .collect();
    if contours.is_empty() {
        return;
    }

    // Containment depth decides what is material and what is a hole: even rings
    // are outlines, odd rings are holes, and a glyph can nest both (an 'e' has
    // two holes, an '8' nests them inside one outline). Counting how many other
    // rings enclose the first vertex is enough and costs nothing.
    let depths: Vec<usize> = (0..contours.len())
        .map(|index| {
            let point = contours[index][0];
            contours
                .iter()
                .enumerate()
                .filter(|(other, ring)| *other != index && point_in_polygon(point, ring))
                .count()
        })
        .collect();

    // Bold is an outline offset that grows the filled region: an outline moves
    // away from its own interior, a hole moves towards the hole centre. The
    // direction therefore depends on both the winding the font produced and
    // whether this ring is a hole.
    if bold > 1.0e-7 {
        for (index, ring) in contours.iter_mut().enumerate() {
            let is_hole = depths[index] % 2 == 1;
            if let Some(grown) = offset_ring(ring, bold, grow_left(ring, is_hole)) {
                *ring = grown;
            }
        }
    }

    // Outline rings run counter-clockwise, holes clockwise. With that single
    // convention the right-hand normal of an edge points out of the solid
    // everywhere, so the side walls need no per-ring special case, and earcut
    // receives the winding it expects.
    for (index, ring) in contours.iter_mut().enumerate() {
        let want_ccw = depths[index] % 2 == 0;
        if (signed_area(ring) > 0.0) != want_ccw {
            ring.reverse();
        }
    }

    // A bevel grows the rim *outwards* past the true outline and leaves the flat
    // face at its full size. That is how a bevel on a curve reads: the edge is
    // rounded outward, the silhouette swells, and the face you read head on is
    // untouched. Insetting the face instead (the opposite arrangement) eats the
    // stroke — a glyph stroke is thin, so a bevel of even a few hundredths
    // consumes the whole counter and closes an 'O' into a disc.
    let outsets: Vec<Option<Vec<[f32; 2]>>> = contours
        .iter()
        .enumerate()
        .map(|(index, ring)| {
            if bevel <= 1.0e-6 || extrude - bevel <= 1.0e-6 {
                return None;
            }
            let grown = offset_ring(ring, bevel, grow_left(ring, depths[index] % 2 == 1))?;
            // Growing an outline only ever widens it, but growing the material
            // into a counter shrinks that counter: if the bevel is wider than
            // the counter the ring inverts. Drop the bevel rather than emit a
            // ring that crosses itself.
            let original = signed_area(ring);
            let grown_area = signed_area(&grown);
            if grown_area.signum() != original.signum()
                || grown_area.abs() < original.abs() * 0.05
            {
                return None;
            }
            Some(grown)
        })
        .collect();

    for (outer_index, outer) in contours.iter().enumerate() {
        if depths[outer_index] % 2 != 0 {
            continue;
        }
        let mut holes = Vec::new();
        for (hole_index, hole) in contours.iter().enumerate() {
            if depths[hole_index] == depths[outer_index] + 1
                && point_in_polygon(hole[0], outer)
            {
                holes.push(hole_index);
            }
        }
        let mut data: Vec<[f32; 2]> = outer.clone();
        let mut hole_indices = Vec::new();
        for hole in &holes {
            hole_indices.push(data.len());
            data.extend_from_slice(&contours[*hole]);
        }
        let mut earcut = Earcut::<f32>::new();
        let mut triangles = Vec::new();
        earcut.earcut(data.iter().copied(), &hole_indices, &mut triangles);
        for triangle in triangles.chunks_exact(3) {
            let points = [
                data[triangle[0]],
                data[triangle[1]],
                data[triangle[2]],
            ];
            let mut order = [0usize, 1, 2];
            if triangle_area(points) < 0.0 {
                order.swap(1, 2);
            }
            let front = [points[order[0]], points[order[1]], points[order[2]]];
            builder.triangle(
                front,
                0.0,
                Vec3::Z,
                [frame.cap(front[0]), frame.cap(front[1]), frame.cap(front[2])],
            );
            if extrude > 1.0e-6 {
                let back = [front[2], front[1], front[0]];
                builder.triangle(
                    back,
                    -extrude,
                    -Vec3::Z,
                    [frame.cap(back[0]), frame.cap(back[1]), frame.cap(back[2])],
                );
            }
        }
    }

    if extrude <= 1.0e-6 {
        return;
    }

    for (index, ring) in contours.iter().enumerate() {
        let rings = wall_rings(ring, outsets[index].as_deref(), extrude, bevel);

        for pair in rings.windows(2) {
            let (a, za) = &pair[0];
            let (b, zb) = &pair[1];
            if a.len() != b.len() {
                continue;
            }
            let n = a.len();
            for index in 0..n {
                let next = (index + 1) % n;
                let p0 = a[index];
                let p1 = a[next];
                let p2 = b[next];
                let p3 = b[index];
                let edge = [p1[0] - p0[0], p1[1] - p0[1]];
                let len = (edge[0] * edge[0] + edge[1] * edge[1]).sqrt();
                if len < 1.0e-7 {
                    continue;
                }
                let outward = [edge[1] / len, -edge[0] / len];
                builder.quad(
                    [p0, p1, p2, p3],
                    [*za, *za, *zb, *zb],
                    [
                        frame.wall(p0, *za, outward),
                        frame.wall(p1, *za, outward),
                        frame.wall(p2, *zb, outward),
                        frame.wall(p3, *zb, outward),
                    ],
                    outward,
                );
            }
        }
    }
}

/// The ring stack of one contour's side wall, ordered from the front cap to the
/// back cap.
///
/// With a bevel the wall leaves the face at the true outline, swells outwards by
/// the bevel over one bevel of depth, stays there through the body, and returns
/// to the outline at the back cap. The face therefore keeps its full size and
/// the edge rounds *outwards*, which is what a bevel on a curve looks like.
///
/// Tucking the wall inwards under the cap — the opposite arrangement — reads as
/// a groove cut inwards, and insetting the face itself is worse still: a glyph
/// stroke is thin, so the face collapses and a counter like an 'O' closes up.
///
/// When the offset collapses or the bevel would eat the whole extrusion, the
/// wall stays a plain quad strip.
fn wall_rings(
    ring: &[[f32; 2]],
    outset: Option<&[[f32; 2]]>,
    extrude: f32,
    bevel: f32,
) -> Vec<(Vec<[f32; 2]>, f32)> {
    match outset {
        Some(outset) if bevel > 1.0e-6 && extrude - bevel > 1.0e-6 => vec![
            (ring.to_vec(), 0.0),
            (outset.to_vec(), -bevel),
            (outset.to_vec(), -(extrude - bevel)),
            (ring.to_vec(), -extrude),
        ],
        _ => vec![(ring.to_vec(), 0.0), (ring.to_vec(), -extrude)],
    }
}

fn triangle_area(points: [[f32; 2]; 3]) -> f32 {
    (points[1][0] - points[0][0]) * (points[2][1] - points[0][1])
        - (points[2][0] - points[0][0]) * (points[1][1] - points[0][1])
}

fn signed_area(ring: &[[f32; 2]]) -> f32 {
    let mut area = 0.0;
    for index in 0..ring.len() {
        let next = (index + 1) % ring.len();
        area += ring[index][0] * ring[next][1] - ring[next][0] * ring[index][1];
    }
    area * 0.5
}

/// Extents of a set of rings. The mesh builder maps through `UvFrame` instead,
/// so this is only used by the tests to measure a generated mesh.
#[cfg(test)]
fn bounds(contours: &[Vec<[f32; 2]>]) -> ([f32; 2], [f32; 2]) {
    let mut min = [f32::INFINITY, f32::INFINITY];
    let mut max = [f32::NEG_INFINITY, f32::NEG_INFINITY];
    for point in contours.iter().flatten() {
        min[0] = min[0].min(point[0]);
        min[1] = min[1].min(point[1]);
        max[0] = max[0].max(point[0]);
        max[1] = max[1].max(point[1]);
    }
    (min, max)
}

fn point_in_polygon(point: [f32; 2], ring: &[[f32; 2]]) -> bool {
    let mut inside = false;
    let mut previous = ring.len().saturating_sub(1);
    for current in 0..ring.len() {
        let a = ring[current];
        let b = ring[previous];
        if (a[1] > point[1]) != (b[1] > point[1]) {
            let x = (b[0] - a[0]) * (point[1] - a[1]) / (b[1] - a[1]) + a[0];
            if point[0] < x {
                inside = !inside;
            }
        }
        previous = current;
    }
    inside
}

/// Which side of the edges a growth offset has to move towards. An outline ring
/// grows away from its own interior, a hole ring grows towards the hole centre,
/// so the answer is the opposite for the two and depends on the winding the
/// font happened to use.
fn grow_left(ring: &[[f32; 2]], is_hole: bool) -> bool {
    let ccw = signed_area(ring) > 0.0;
    if is_hole {
        ccw
    } else {
        !ccw
    }
}

/// Move every vertex of a ring by `distance` along its edge normals.
///
/// `left` picks the side: `true` follows the left-hand normal of the edge,
/// `false` the right-hand one. Corners are mitred, but a miter is clamped at
/// `MITER_LIMIT` so a sharp serif tip grows by a bounded amount instead of
/// shooting off towards infinity. Fonts are full of near-zero angles, so
/// bailing out on them would silently disable bold and bevel altogether.
fn offset_ring(points: &[[f32; 2]], distance: f32, left: bool) -> Option<Vec<[f32; 2]>> {
    const MITER_LIMIT: f32 = 3.0;
    if distance.abs() < 1.0e-7 || points.len() < 3 {
        return Some(points.to_vec());
    }
    let n = points.len();
    let mut out = Vec::with_capacity(n);
    for index in 0..n {
        let previous = points[(index + n - 1) % n];
        let current = points[index];
        let next = points[(index + 1) % n];
        let mut e0 = [current[0] - previous[0], current[1] - previous[1]];
        let mut e1 = [next[0] - current[0], next[1] - current[1]];
        let len0 = (e0[0] * e0[0] + e0[1] * e0[1]).sqrt();
        let len1 = (e1[0] * e1[0] + e1[1] * e1[1]).sqrt();
        if len0 < 1.0e-7 || len1 < 1.0e-7 {
            // A duplicated point has no direction of its own; leaving it in
            // place keeps the ring length, which the wall builder requires.
            out.push(current);
            continue;
        }
        e0[0] /= len0;
        e0[1] /= len0;
        e1[0] /= len1;
        e1[1] /= len1;
        let n0 = if left { [-e0[1], e0[0]] } else { [e0[1], -e0[0]] };
        let n1 = if left { [-e1[1], e1[0]] } else { [e1[1], -e1[0]] };
        let mut normal = [n0[0] + n1[0], n0[1] + n1[1]];
        let length = (normal[0] * normal[0] + normal[1] * normal[1]).sqrt();
        if length < 1.0e-5 {
            // The two edges double back on each other (a zero-width spike).
            out.push([current[0] + n0[0] * distance, current[1] + n0[1] * distance]);
            continue;
        }
        normal[0] /= length;
        normal[1] /= length;
        let denominator = normal[0] * n0[0] + normal[1] * n0[1];
        if denominator < 1.0 / MITER_LIMIT {
            // Sharp corner: move by the plain distance along the bisector.
            out.push([current[0] + normal[0] * distance, current[1] + normal[1] * distance]);
            continue;
        }
        let scale = distance / denominator;
        out.push([current[0] + normal[0] * scale, current[1] + normal[1] * scale]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(body: &str, extrude: f32) -> TextMeshStyle {
        TextMeshStyle {
            body: body.into(),
            font: fonts::BUNDLED_SELECTOR.into(),
            size: 1.0,
            resolution: 64.0,
            spacing: 0.0,
            line_spacing: 0.0,
            shear: 0.0,
            align: 1,
            extrude,
            bevel: 0.0,
            bold: false,
            underline: false,
        }
    }

    #[test]
    fn empty_text_has_no_mesh() {
        assert!(build(&style("   ", 0.2)).is_none());
    }

    #[test]
    fn extruded_text_has_caps_and_side_walls() {
        let mesh = build(&style("NODA", 0.25)).expect("mesh");
        assert!(mesh.triangle_count() > 0);
        let (min, max) = mesh.bounds().expect("bounds");
        assert!(min.z < -0.24, "back cap must sit at -extrude: {min:?}");
        assert!(max.z.abs() < 1.0e-5, "front cap must stay at z=0: {max:?}");
        assert!(mesh.vertices.iter().any(|v| v.normal.z > 0.9));
        assert!(mesh.vertices.iter().any(|v| v.normal.z < -0.9));
        assert!(mesh
            .vertices
            .iter()
            .any(|v| v.normal.x.abs() + v.normal.y.abs() > 0.5));
    }

    #[test]
    fn centered_text_is_centered_on_x() {
        let mesh = build(&style("I", 0.0)).expect("mesh");
        let (min, max) = mesh.bounds().expect("bounds");
        assert!((min.x + max.x).abs() < 0.05, "{min:?} {max:?}");
    }

    #[test]
    fn holes_do_not_break_the_cap_triangulation() {
        let mesh = build(&style("O", 0.0)).expect("mesh");
        assert!(mesh.triangle_count() > 8);
    }

    #[test]
    fn offset_ring_can_grow_and_shrink_a_square() {
        let square = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let grown = offset_ring(&square, 0.1, false).expect("grown");
        let shrunk = offset_ring(&square, 0.1, true).expect("shrunk");
        let (gmin, gmax) = bounds(&[grown]);
        let (smin, smax) = bounds(&[shrunk]);
        assert!(gmin[0] < -0.09 && gmin[1] < -0.09);
        assert!(gmax[0] > 1.09 && gmax[1] > 1.09);
        assert!(smin[0] > 0.09 && smin[1] > 0.09);
        assert!(smax[0] < 0.91 && smax[1] < 0.91);
    }

    #[test]
    fn uvs_span_the_whole_block_not_each_glyph() {
        // Two stems: the second one starts halfway across the block. Under the
        // old per-glyph mapping every glyph restarted at u = 0, so the leftmost
        // vertex of the right-hand glyph would sit near 0 instead of ~0.5.
        let mesh = build(&style("II", 0.0)).expect("mesh");
        let (min, max) = mesh.bounds().expect("bounds");
        let mid_x = (min.x + max.x) * 0.5;
        let rightmost_glyph = mesh
            .vertices
            .iter()
            .filter(|v| v.position.x > mid_x)
            .min_by(|a, b| a.position.x.total_cmp(&b.position.x))
            .expect("a vertex on the right half");
        assert!(
            rightmost_glyph.uv[0] > 0.4,
            "the right-hand glyph must be mapped into the right half: u={}",
            rightmost_glyph.uv[0]
        );
        let u_min = mesh.vertices.iter().map(|v| v.uv[0]).fold(f32::INFINITY, f32::min);
        let u_max = mesh
            .vertices
            .iter()
            .map(|v| v.uv[0])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(u_min < 0.15 && u_max > 0.85, "UVs must cover the block");
    }

    #[test]
    fn wall_uvs_run_from_the_back_cap_to_the_front_cap() {
        let mesh = build(&style("I", 0.4)).expect("mesh");
        let walls: Vec<_> = mesh
            .vertices
            .iter()
            .filter(|v| v.normal.z.abs() < 0.5)
            .collect();
        assert!(!walls.is_empty(), "an extruded I needs side walls");
        for v in &walls {
            assert!(
                (-0.001..=1.001).contains(&v.uv[1]),
                "wall V must stay in 0..1: {}",
                v.uv[1]
            );
            assert!(
                (-0.001..=1.001).contains(&v.uv[0]),
                "wall U must stay in 0..1: {}",
                v.uv[0]
            );
        }
        // V is 1 at the front cap (z = 0) and 0 at the back cap.
        let front = walls
            .iter()
            .filter(|v| v.position.z.abs() < 1.0e-5)
            .map(|v| v.uv[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(front > 0.99, "front wall vertices must read V = 1: {front}");
    }

    #[test]
    fn identical_styles_reuse_the_cached_mesh() {
        let style = style("CACHE", 0.1);
        let a = build(&style).expect("mesh");
        let b = build(&style).expect("mesh");
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn hole_walls_face_into_the_hole() {
        // The counter of an 'O' is a hole: its side walls must look inwards,
        // towards the glyph centre, while the outline walls look outwards. If
        // the hole ring kept the outline winding both sets would face out.
        let mesh = build(&style("O", 0.2)).expect("mesh");
        let (min, max) = mesh.bounds().expect("bounds");
        let centre = [(min.x + max.x) * 0.5, (min.y + max.y) * 0.5];
        let mut inward = 0;
        let mut outward = 0;
        for v in &mesh.vertices {
            if v.normal.z.abs() > 0.5 {
                continue;
            }
            let d = [v.position.x - centre[0], v.position.y - centre[1]];
            match v.normal.x * d[0] + v.normal.y * d[1] {
                facing if facing < 0.0 => inward += 1,
                facing if facing > 0.0 => outward += 1,
                _ => {}
            }
        }
        assert!(inward > 0, "hole walls must face inwards");
        assert!(outward > 0, "outline walls must face outwards");
    }

    #[test]
    fn bold_widens_the_outline() {
        let plain = build(&style("I", 0.0)).expect("plain");
        let mut heavy_style = style("I", 0.0);
        heavy_style.bold = true;
        let heavy = build(&heavy_style).expect("bold");
        let (pmin, pmax) = plain.bounds().expect("plain bounds");
        let (hmin, hmax) = heavy.bounds().expect("bold bounds");
        assert!(
            hmax.x - hmin.x > pmax.x - pmin.x,
            "bold must grow the glyph: {hmin:?} {hmax:?} vs {pmin:?} {pmax:?}"
        );
    }

    #[test]
    fn bevel_adds_a_ring_to_the_wall() {
        let plain = build(&style("I", 0.4)).expect("plain");
        let mut bevelled_style = style("I", 0.4);
        // An 'I' stem is ~0.063 wide, so the bevel has to stay under half of
        // that or the offset inverts and the bevel is (correctly) dropped.
        bevelled_style.bevel = 0.02;
        let bevelled = build(&bevelled_style).expect("bevel");
        assert!(
            bevelled.vertices.len() > plain.vertices.len(),
            "a bevel must split the wall into two rings"
        );

        // And it must round outwards: the flat face is the narrow ring and the
        // widest point is the rim, one bevel behind it.
        let width_at = |mesh: &Mesh, target: f32| {
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for vertex in &mesh.vertices {
                if (vertex.position.z - target).abs() > 1.0e-4 {
                    continue;
                }
                min = min.min(vertex.position.x);
                max = max.max(vertex.position.x);
            }
            max - min
        };
        let cap = width_at(&bevelled, 0.0);
        let rim = width_at(&bevelled, -bevelled_style.bevel);
        assert!(
            cap > 0.0 && rim > cap + 1.0e-4,
            "the cap ({cap}) must be narrower than the rim ({rim})"
        );
    }

    /// The bevel must round the rim *outwards*: the face keeps its full size and
    /// the silhouette swells past the true outline. The opposite arrangement
    /// tucks the wall under the cap and reads as a groove cut inwards.
    #[test]
    fn bevel_widens_the_rim_past_the_outline() {
        let square = vec![[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]];
        // A square is CCW, so `grow_left` is false and `true` shrinks it.
        let outset = offset_ring(&square, 0.1, false).expect("outset");
        let rings = wall_rings(&square, Some(&outset), 0.4, 0.1);
        assert_eq!(rings.len(), 4, "front shoulder, body, back shoulder");

        let width = |ring: &[[f32; 2]]| {
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for point in ring {
                min = min.min(point[0]);
                max = max.max(point[0]);
            }
            max - min
        };

        // The face is the true outline, untouched, at the front plane.
        assert!((rings[0].1 - 0.0).abs() < 1.0e-6);
        assert!((width(&rings[0].0) - width(&square)).abs() < 1.0e-4);

        // One bevel deep the rim has swelled outwards, and the body stays there.
        assert!((rings[1].1 + 0.1).abs() < 1.0e-6);
        assert!(
            width(&rings[1].0) > width(&square) + 1.0e-4,
            "the rim must swell past the outline, got {} vs {}",
            width(&rings[1].0),
            width(&square)
        );
        assert!(width(&rings[2].0) > width(&square) + 1.0e-4);

        // And the back cap returns to the outline.
        assert!((rings[3].1 + 0.4).abs() < 1.0e-6);
        assert!((width(&rings[3].0) - width(&square)).abs() < 1.0e-4);
    }

    /// Without a bevel the wall must stay a single quad strip at the outline.
    #[test]
    fn wall_without_a_bevel_keeps_the_outline() {
        let square = vec![[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]];
        let rings = wall_rings(&square, None, 0.4, 0.0);
        assert_eq!(rings.len(), 2);
        assert_eq!(rings[0].0, square);
        assert_eq!(rings[1].0, square);
        assert!((rings[0].1 - 0.0).abs() < 1.0e-6);
        assert!((rings[1].1 + 0.4).abs() < 1.0e-6);
    }

    /// A bevel must never touch the face. Insetting the face used to eat the
    /// stroke: an 'O' went from a ring to a sliver at bevel 0.04 and to a solid
    /// disc at 0.12. The face area has to be identical with and without a bevel.
    #[test]
    fn bevel_leaves_the_face_untouched() {
        let cap_area = |mesh: &Mesh| {
            let mut total = 0.0f64;
            for triangle in mesh.indices.chunks_exact(3) {
                let point: Vec<_> = triangle
                    .iter()
                    .map(|index| mesh.vertices[*index as usize].position)
                    .collect();
                if !point.iter().all(|p| p.z.abs() < 1.0e-4) {
                    continue;
                }
                let double = (point[1].x - point[0].x) * (point[2].y - point[0].y)
                    - (point[2].x - point[0].x) * (point[1].y - point[0].y);
                total += (double as f64).abs() * 0.5;
            }
            total
        };

        let plain = build(&style("O", 0.3)).expect("plain");
        let face = cap_area(&plain);
        assert!(face > 0.0, "the 'O' must have a face");

        for bevel in [0.04f32, 0.12] {
            let mut st = style("O", 0.3);
            st.bevel = bevel;
            let bevelled = build(&st).expect("bevel");
            let got = cap_area(&bevelled);
            assert!(
                (got - face).abs() < 1.0e-4,
                "a bevel must not reshape the face: bevel {bevel} gave {got}, plain {face}"
            );
        }
    }


}
