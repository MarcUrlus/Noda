//! FBX mesh, material and transform-animation import.
//!
//! [`crate::engine::fbx`] decodes the container (binary 7.x and ASCII) into a
//! generic record tree; this module interprets the parts a 3D Model needs:
//!
//! * `Objects/Geometry` — control points, polygon indices, normals, UVs and
//!   per-polygon material assignment.
//! * `Objects/Model` — the node hierarchy, with `Lcl Translation`,
//!   `Lcl Rotation`, `Lcl Scaling` and `PreRotation`.
//! * `Objects/Material` — diffuse/specular/emissive colour and shininess.
//! * `Objects/AnimationCurveNode` + `AnimationCurve` — the animated TRS
//!   channels, linked to their model through `OP` connections.
//!
//! Two conventions need converting. FBX stores lengths in centimetres (or
//! whatever `UnitScaleFactor` says) while Noda's world unit is a metre, and
//! FBX may be Z-up while Noda is Y-up. Both are handled by folding a single
//! root matrix into every top-level node, so nested rotations stay in the
//! file's own space and come out right through composition.
//!
//! Skinning is not implemented: a skinned mesh is imported in its bind pose
//! and its bones are ignored, which is the honest result for a compositor
//! that has no skeleton to bind to.

use std::collections::HashMap;
use std::path::Path;

use crate::engine::fbx::{self, Node, Prop};

use super::math::{Mat4, Vec3};
use super::material::PbrMaterial;
use super::mesh::{Mesh, MeshVertex};
use super::model::{AnimNode, Animation, Model, ModelPart, PartAnim, RotateTrack, Vec3Track};

/// Read an FBX file from disk as a model.
pub fn load_fbx(path: &Path) -> Result<Model, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut model = parse_fbx_model(&bytes)?;
    if model.is_empty() {
        return Err(format!("{} contains no polygon geometry", path.display()));
    }
    if model.name.is_empty() {
        model.name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    Ok(model)
}

/// A connection between two FBX objects.
#[derive(Clone, Debug)]
struct Link {
    src: i64,
    dst: i64,
    /// `OO` (object to object) or `OP` (object to property).
    kind: String,
    /// Property label for `OP` links, e.g. `Lcl Translation` or `d|X`.
    label: String,
}

fn props_of(node: &Node) -> HashMap<String, Vec<Prop>> {
    fbx::properties70(node)
}

fn prop_vec3(map: &HashMap<String, Vec<Prop>>, key: &str) -> Option<[f32; 3]> {
    let values = map.get(key)?;
    let mut out = [0.0f32; 3];
    let mut seen = 0;
    for (i, v) in values.iter().take(3).enumerate() {
        if let Some(v) = v.as_f64() {
            out[i] = v as f32;
            seen += 1;
        }
    }
    (seen == 3).then_some(out)
}

fn prop_scalar(map: &HashMap<String, Vec<Prop>>, key: &str) -> Option<f32> {
    map.get(key)?.first()?.as_f64().map(|v| v as f32)
}

fn object_name(node: &Node) -> String {
    // Objects carry `id, "Class::Name", "SubClass"`; the middle value is the
    // human name, and the class prefix is redundant with the record type.
    node.props
        .get(1)
        .and_then(Prop::as_str)
        .map(|s| match s.split_once("::") {
            Some((_, name)) => name.to_string(),
            None => s.to_string(),
        })
        .unwrap_or_default()
}

fn object_class(node: &Node) -> String {
    node.props
        .get(2)
        .and_then(Prop::as_str)
        .unwrap_or("")
        .to_string()
}

/// The settings that convert FBX space into Noda space.
struct Units {
    /// World units per FBX unit: centimetre files give 0.01, metre files 1.0.
    world_scale: f32,
    /// Root matrix folding the file's up axis into Noda's Y-up.
    axis: Mat4,
    /// Whether [`Units::axis`] is anything other than the identity.
    z_up: bool,
}

fn units_from(root: &Node) -> Units {
    let settings = root
        .child("GlobalSettings")
        .map(props_of)
        .unwrap_or_default();
    // `UnitScaleFactor` is how many centimetres one FBX unit spans.
    let factor = prop_scalar(&settings, "UnitScaleFactor").unwrap_or(1.0);
    let factor = if factor.is_finite() && factor > 0.0 {
        factor
    } else {
        1.0
    };
    let up_axis = prop_scalar(&settings, "UpAxis").unwrap_or(1.0) as i32;
    Units {
        world_scale: factor / 100.0,
        // Z-up: (x, y, z) -> (x, z, -y) is a -90° turn about X.
        axis: if up_axis == 2 {
            Mat4::rotation_x(-90.0)
        } else {
            Mat4::IDENTITY
        },
        z_up: up_axis == 2,
    }
}

fn ticks_per_second(root: &Node) -> f64 {
    let settings = root
        .child("GlobalSettings")
        .map(props_of)
        .unwrap_or_default();
    let unit_time = settings
        .get("UnitTime")
        .and_then(|v| v.first())
        .and_then(Prop::as_f64)
        .unwrap_or(46_186_158_000.0);
    if unit_time.is_finite() && unit_time > 0.0 {
        unit_time
    } else {
        46_186_158_000.0
    }
}

/// Local transform of a `Model` record: `T · PreRotation · Rotation · Scale`.
fn model_local(map: &HashMap<String, Vec<Prop>>, units: &Units) -> Mat4 {
    let mut translate = prop_vec3(map, "Lcl Translation").unwrap_or([0.0; 3]);
    for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
        if let Some(v) = prop_scalar(map, &format!("d|{axis}")) {
            translate[i] = v;
        }
    }
    let translate = Vec3::new(
        translate[0] * units.world_scale,
        translate[1] * units.world_scale,
        translate[2] * units.world_scale,
    );
    let rotate = prop_vec3(map, "Lcl Rotation").unwrap_or([0.0; 3]);
    let pre = prop_vec3(map, "PreRotation").unwrap_or([0.0; 3]);
    let scale = prop_vec3(map, "Lcl Scaling").unwrap_or([1.0; 3]);
    Mat4::translation(translate)
        * super::model::euler_xyz_matrix(pre)
        * super::model::euler_xyz_matrix(rotate)
        * Mat4::scaling(Vec3::from_array(scale))
}

fn material_from(map: &HashMap<String, Vec<Prop>>, name: String) -> PbrMaterial {
    let diffuse = prop_vec3(map, "DiffuseColor").unwrap_or([1.0; 3]);
    let diffuse_factor = prop_scalar(map, "DiffuseFactor").unwrap_or(1.0);
    let transparency = prop_scalar(map, "TransparencyFactor")
        .or_else(|| prop_scalar(map, "TransparentColor").map(|_| 0.0))
        .unwrap_or(0.0);
    let opacity = prop_scalar(map, "Opacity").unwrap_or(1.0 - transparency);
    let emissive = prop_vec3(map, "EmissiveColor").unwrap_or([0.0; 3]);
    let emissive_factor = prop_scalar(map, "EmissiveFactor").unwrap_or(1.0);
    // FBX exposes a Phong-style specular exponent. The same remap used for
    // MTL's `Ns` keeps 0 glossy and 1000 rough.
    let shininess = prop_scalar(map, "ShininessExponent")
        .or_else(|| prop_scalar(map, "Shininess"))
        .unwrap_or(20.0)
        .clamp(0.0, 1000.0);
    PbrMaterial {
        name,
        base_color: [
            diffuse[0] * diffuse_factor,
            diffuse[1] * diffuse_factor,
            diffuse[2] * diffuse_factor,
            opacity.clamp(0.0, 1.0),
        ],
        // FBX has no metallic channel; keep everything dielectric rather than
        // guessing from the specular colour.
        metallic: 0.0,
        roughness: 1.0 - (shininess / 1000.0).sqrt(),
        reflection: 1.0,
        emissive: [
            emissive[0] * emissive_factor,
            emissive[1] * emissive_factor,
            emissive[2] * emissive_factor,
        ],
        double_sided: true,
        alpha_cutoff: None,
        base_color_texture: None,
        metallic_texture: None,
        roughness_texture: None,
        cutoff_texture: None,
        displacement: None,
    }
}

/// How a layer element maps a polygon corner to its value array.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mapping {
    ByControlPoint,
    ByPolygonVertex,
    ByPolygon,
}

impl Mapping {
    fn from_str(text: &str) -> Mapping {
        match text {
            "ByControlPoint" | "ByVertice" | "ByVertex" => Mapping::ByControlPoint,
            "ByPolygon" => Mapping::ByPolygon,
            _ => Mapping::ByPolygonVertex,
        }
    }
}

/// One `LayerElement*` record, flattened into something indexable.
struct LayerElement {
    mapping: Mapping,
    direct: bool,
    /// Flat value array: 3 floats per normal, 2 per UV.
    values: Vec<f32>,
    /// Remap table, empty when `direct`.
    indices: Vec<i64>,
    stride: usize,
}

impl LayerElement {
    fn from_node(node: &Node, value_name: &str, stride: usize) -> Option<LayerElement> {
        let values: Vec<f32> = node
            .child(value_name)?
            .first()?
            .as_array()?
            .iter()
            .map(|v| *v as f32)
            .collect();
        if values.is_empty() {
            return None;
        }
        let mapping = node
            .child("MappingInformationType")
            .and_then(|n| n.first())
            .and_then(Prop::as_str)
            .unwrap_or("ByPolygonVertex");
        let reference = node
            .child("ReferenceInformationType")
            .and_then(|n| n.first())
            .and_then(Prop::as_str)
            .unwrap_or("Direct");
        let indices = node
            .child(&format!("{value_name}Index"))
            .or_else(|| node.child("Index"))
            .and_then(|n| n.first())
            .and_then(Prop::as_int_array)
            .unwrap_or_default();
        Some(LayerElement {
            mapping: Mapping::from_str(mapping),
            direct: !reference.eq_ignore_ascii_case("IndexToDirect"),
            values,
            indices,
            stride,
        })
    }

    /// The row index into `values` for one polygon corner.
    fn row(&self, control: usize, polygon_vertex: usize, polygon: usize) -> Option<usize> {
        let raw = match self.mapping {
            Mapping::ByControlPoint => control,
            Mapping::ByPolygonVertex => polygon_vertex,
            Mapping::ByPolygon => polygon,
        };
        let row = if self.direct {
            raw
        } else {
            usize::try_from(*self.indices.get(raw)?).ok()?
        };
        (row + 1 <= self.values.len() / self.stride).then_some(row)
    }

    fn vec3(&self, row: usize) -> Vec3 {
        let at = row * 3;
        Vec3::new(self.values[at], self.values[at + 1], self.values[at + 2])
    }

    fn uv(&self, row: usize) -> [f32; 2] {
        let at = row * 2;
        [self.values[at], self.values[at + 1]]
    }
}

/// Find a layer element either directly under the geometry or in `Layer: 0`.
fn layer_element<'a>(geometry: &'a Node, name: &str) -> Option<&'a Node> {
    if let Some(found) = geometry.child(name) {
        return Some(found);
    }
    for layer in geometry.children_named("Layer") {
        if let Some(found) = layer.child(name) {
            return Some(found);
        }
    }
    None
}

/// Split a geometry's polygons into one mesh per material.
fn build_geometry(
    geometry: &Node,
    materials: &[PbrMaterial],
) -> Vec<(Mesh, PbrMaterial)> {
    let Some(points) = geometry
        .child("Vertices")
        .and_then(|n| n.first())
        .and_then(Prop::as_array)
    else {
        return Vec::new();
    };
    let Some(polygon_indices) = geometry
        .child("PolygonVertexIndex")
        .and_then(|n| n.first())
        .and_then(Prop::as_int_array)
    else {
        return Vec::new();
    };
    if points.len() < 3 || polygon_indices.len() < 3 {
        return Vec::new();
    }
    let positions: Vec<Vec3> = points
        .chunks_exact(3)
        .map(|c| Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32))
        .collect();
    if positions.is_empty() {
        return Vec::new();
    }

    let normals = layer_element(geometry, "LayerElementNormal")
        .and_then(|n| LayerElement::from_node(n, "Normals", 3));
    let uvs = layer_element(geometry, "LayerElementUV")
        .and_then(|n| LayerElement::from_node(n, "UV", 2));
    let polygon_materials: Vec<usize> = layer_element(geometry, "LayerElementMaterial")
        .and_then(|n| {
            let mapping = n
                .child("MappingInformationType")
                .and_then(|m| m.first())
                .and_then(Prop::as_str)
                .unwrap_or("AllSame")
                .to_string();
            let values = n
                .child("Materials")?
                .first()?
                .as_int_array()?;
            Some((mapping, values))
        })
        .map(|(mapping, values)| {
            if mapping == "ByPolygon" {
                values.iter().map(|v| (*v).max(0) as usize).collect()
            } else {
                // AllSame: one material for the whole geometry.
                Vec::new()
            }
        })
        .unwrap_or_default();

    // Walk the polygons once, fan-triangulating and collecting each triangle
    // under the material its polygon was assigned.
    struct Bucket {
        mesh: Mesh,
        material: usize,
        corners: HashMap<(usize, usize, usize, usize), u32>,
    }
    let mut buckets: Vec<Bucket> = Vec::new();
    // Index into `polygon_indices` where the current polygon starts; the
    // `ByPolygonVertex` layers are indexed by that same running counter.
    let mut pv_start = 0usize;
    let mut polygon = 0usize;
    let mut current: Vec<usize> = Vec::new();

    let material_for = |polygon: usize| -> usize {
        polygon_materials.get(polygon).copied().unwrap_or(0)
    };

    let flush = |polygon: usize,
                     pv_start: usize,
                     corners: &[usize],
                     buckets: &mut Vec<Bucket>| {
        if corners.len() < 3 {
            return;
        }
        let material = material_for(polygon);
        let bucket_at = buckets.iter().position(|b| b.material == material);
        let at = match bucket_at {
            Some(at) => at,
            None => {
                buckets.push(Bucket {
                    mesh: Mesh::default(),
                    material,
                    corners: HashMap::new(),
                });
                buckets.len() - 1
            }
        };
        let bucket = &mut buckets[at];
        let face_normal = {
            let a = positions[corners[0]];
            let b = positions[corners[1]];
            let c = positions[corners[2]];
            let n = (b - a).cross(c - a);
            if n.length() > 1.0e-8 {
                n.normalized()
            } else {
                Vec3::Z
            }
        };
        let mut emitted = Vec::with_capacity(corners.len());
        for (local, &control) in corners.iter().enumerate() {
            let pv = pv_start + local;
            let normal_row = normals
                .as_ref()
                .and_then(|layer| layer.row(control, pv, polygon));
            let uv_row = uvs.as_ref().and_then(|layer| layer.row(control, pv, polygon));
            let key = (
                control,
                uv_row.unwrap_or(usize::MAX),
                normal_row.unwrap_or(usize::MAX),
                // Faces without normals keep their own corners so a computed
                // normal does not smear across a crease.
                if normal_row.is_none() { polygon + 1 } else { 0 },
            );
            let index = if let Some(&i) = bucket.corners.get(&key) {
                i
            } else {
                let i = bucket.mesh.vertices.len() as u32;
                bucket.mesh.vertices.push(MeshVertex {
                    position: positions[control],
                    normal: normal_row
                        .and_then(|row| normals.as_ref().map(|layer| layer.vec3(row)))
                        .unwrap_or(face_normal),
                    uv: uv_row
                        .and_then(|row| uvs.as_ref().map(|layer| layer.uv(row)))
                        .unwrap_or([0.0, 0.0]),
                });
                bucket.corners.insert(key, i);
                i
            };
            emitted.push(index);
        }
        for i in 1..emitted.len() - 1 {
            bucket.mesh.indices.push(emitted[0]);
            bucket.mesh.indices.push(emitted[i]);
            bucket.mesh.indices.push(emitted[i + 1]);
        }
    };

    for (i, &raw) in polygon_indices.iter().enumerate() {
        // A negative index marks the last corner of a polygon: -1 - index.
        if raw < 0 {
            let index = (-raw - 1) as usize;
            if index < positions.len() {
                current.push(index);
            }
            flush(polygon, pv_start, &current, &mut buckets);
            current.clear();
            polygon += 1;
            pv_start = i + 1;
        } else if (raw as usize) < positions.len() {
            current.push(raw as usize);
        }
    }
    // A file that forgot the closing negative index still gets its last face.
    if current.len() >= 3 {
        flush(polygon, pv_start, &current, &mut buckets);
    }

    buckets
        .into_iter()
        .filter(|b| !b.mesh.is_empty())
        .map(|mut bucket| {
            let material = materials
                .get(bucket.material)
                .cloned()
                .unwrap_or_default();
            bucket.mesh.name = material.name.clone();
            (bucket.mesh, material)
        })
        .collect()
}

/// Build a track from three per-axis curves.
///
/// The three curves rarely share a time base, so the union of their keys is
/// sampled and each axis is evaluated at every union time. That yields one
/// track the sampler can interpolate in a single pass.
fn vec3_track(axes: [Option<(Vec<f32>, Vec<f32>)>; 3]) -> Option<Vec3Track> {
    let mut times: Vec<f32> = Vec::new();
    for axis in axes.iter().flatten() {
        times.extend_from_slice(&axis.0);
    }
    if times.is_empty() {
        return None;
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    times.dedup_by(|a, b| (*a - *b).abs() < 1.0e-6);
    let mut values = Vec::with_capacity(times.len());
    for t in &times {
        let mut row = [0.0f32; 3];
        for (i, axis) in axes.iter().enumerate() {
            if let Some((at, vals)) = axis {
                row[i] = sample_curve(at, vals, *t);
            }
        }
        values.push(row);
    }
    Some(Vec3Track { times, values })
}

fn sample_curve(times: &[f32], values: &[f32], t: f32) -> f32 {
    if times.is_empty() || values.is_empty() {
        return 0.0;
    }
    if t <= times[0] {
        return values[0];
    }
    let last = times.len().min(values.len()) - 1;
    if t >= times[last] {
        return values[last];
    }
    for i in 1..=last {
        if t <= times[i] {
            let span = times[i] - times[i - 1];
            if span.abs() < 1.0e-9 {
                return values[i];
            }
            let mix = (t - times[i - 1]) / span;
            return values[i - 1] + (values[i] - values[i - 1]) * mix;
        }
    }
    values[last]
}

fn curve_times_values(node: &Node, ticks: f64) -> Option<(Vec<f32>, Vec<f32>)> {
    let times = node.child("KeyTime")?.first()?.as_int_array()?;
    let values = node
        .child("KeyValueFloat")
        .or_else(|| node.child("KeyValueDouble"))
        .and_then(|n| n.first())?
        .as_array()?;
    let scale = if ticks > 0.0 { 1.0 / ticks } else { 0.0 };
    Some((
        times
            .iter()
            .map(|t| (*t as f64 * scale) as f32)
            .collect(),
        values.iter().map(|v| *v as f32).collect(),
    ))
}

/// Parse an FBX byte buffer into a model.
pub fn parse_fbx_model(bytes: &[u8]) -> Result<Model, String> {
    let root = fbx::parse_tree(bytes)?;
    let units = units_from(&root);
    let ticks = ticks_per_second(&root);

    let objects = root
        .child("Objects")
        .ok_or_else(|| "FBX file has no Objects section".to_string())?;
    let by_id: HashMap<i64, &Node> = objects
        .children
        .iter()
        .filter_map(|n| Some((n.id()?, n)))
        .collect();

    let mut links: Vec<Link> = Vec::new();
    if let Some(conn) = root.child("Connections") {
        for c in conn.children_named("C") {
            let (Some(src), Some(dst)) = (
                c.props.get(1).and_then(Prop::as_i64),
                c.props.get(2).and_then(Prop::as_i64),
            ) else {
                continue;
            };
            links.push(Link {
                src,
                dst,
                kind: c
                    .props
                    .first()
                    .and_then(Prop::as_str)
                    .unwrap_or("OO")
                    .to_string(),
                label: c.props.get(3).and_then(Prop::as_str).unwrap_or("").to_string(),
            });
        }
    }

    // Every `Model` record is a node in the hierarchy, whether or not it owns
    // geometry: a mesh parented to an empty must still move with it.
    let models: Vec<&Node> = objects
        .children_named("Model")
        .filter(|n| n.id().is_some())
        .collect();
    if models.is_empty() {
        return Err("FBX file contains no Model objects".into());
    }
    let model_index: HashMap<i64, usize> = models
        .iter()
        .enumerate()
        .filter_map(|(i, n)| Some((n.id()?, i)))
        .collect();

    let mut parents: Vec<Option<usize>> = vec![None; models.len()];
    for link in &links {
        if link.kind != "OO" {
            continue;
        }
        let (Some(&child), Some(&parent)) =
            (model_index.get(&link.src), model_index.get(&link.dst))
        else {
            continue;
        };
        if child != parent {
            parents[child] = Some(parent);
        }
    }

    let mut model = Model::default();
    let mut nodes: Vec<AnimNode> = Vec::with_capacity(models.len() + 1);
    for record in models.iter() {
        let map = props_of(record);
        nodes.push(AnimNode {
            rest: model_local(&map, &units),
            parent: parents[nodes.len()],
            track: None,
        });
    }
    // The up-axis conversion belongs *above* the file's own roots rather than
    // baked into them: a node's animated channels replace its local transform,
    // so anything folded into `rest` would be dropped as soon as the file
    // animates that node.
    if units.z_up && nodes.iter().any(|node| node.parent.is_none()) {
        let root = nodes.len();
        nodes.push(AnimNode {
            rest: units.axis,
            parent: None,
            track: None,
        });
        for node in nodes.iter_mut().take(root) {
            if node.parent.is_none() {
                node.parent = Some(root);
            }
        }
    }

    // Geometry and materials hang off their model through `OO` links.
    let mut part_node: Vec<Option<usize>> = Vec::new();
    for (index, record) in models.iter().enumerate() {
        let Some(id) = record.id() else { continue };
        let materials: Vec<PbrMaterial> = links
            .iter()
            .filter(|l| l.kind == "OO" && l.dst == id)
            .filter_map(|l| by_id.get(&l.src))
            .filter(|n| n.name == "Material")
            .map(|n| material_from(&props_of(n), object_name(n)))
            .collect();
        for geometry in links
            .iter()
            .filter(|l| l.kind == "OO" && l.dst == id)
            .filter_map(|l| by_id.get(&l.src))
            .filter(|n| n.name == "Geometry")
        {
            // `Mesh` is the only geometry kind that carries polygons; NURBS
            // and shape records are skipped rather than mis-read.
            let class = object_class(geometry);
            if !class.is_empty() && class != "Mesh" {
                continue;
            }
            for (mesh, material) in build_geometry(geometry, &materials) {
                part_node.push(Some(index));
                model.parts.push(ModelPart {
                    mesh,
                    material,
                    world: Mat4::IDENTITY,
                });
            }
        }
    }

    if model.parts.is_empty() {
        return Err("FBX file contains no polygon geometry".into());
    }

    // Rest world matrices, so a part that is not animated draws exactly where
    // it was authored.
    let world_of = |index: usize, nodes: &[AnimNode]| -> Mat4 {
        let mut world = nodes[index].rest;
        let mut at = nodes[index].parent;
        let mut guard = 0;
        while let Some(parent) = at {
            if guard > 256 {
                break;
            }
            guard += 1;
            world = nodes[parent].rest * world;
            at = nodes[parent].parent;
        }
        world
    };
    let worlds: Vec<Mat4> = (0..nodes.len()).map(|i| world_of(i, &nodes)).collect();
    for (part, node) in part_node.iter().enumerate() {
        if let Some(node) = node {
            model.parts[part].world = worlds[*node];
        }
    }

    // Animation: curves hang off an AnimationCurveNode, which is linked to a
    // model with the property name it drives.
    let mut animated = false;
    for (index, record) in models.iter().enumerate() {
        let Some(id) = record.id() else { continue };
        let mut track = PartAnim::default();
        for curve_node_link in links
            .iter()
            .filter(|l| l.kind == "OP" && l.dst == id && !l.label.is_empty())
        {
            let Some(curve_node) = by_id.get(&curve_node_link.src) else {
                continue;
            };
            if curve_node.name != "AnimationCurveNode" {
                continue;
            }
            let curve_node_id = curve_node_link.src;
            let mut axes: [Option<(Vec<f32>, Vec<f32>)>; 3] = [None, None, None];
            for axis_link in links
                .iter()
                .filter(|l| l.kind == "OP" && l.dst == curve_node_id)
            {
                let Some(curve) = by_id.get(&axis_link.src) else {
                    continue;
                };
                if curve.name != "AnimationCurve" {
                    continue;
                }
                let channel = match axis_link.label.as_str() {
                    "d|X" | "X" => 0,
                    "d|Y" | "Y" => 1,
                    "d|Z" | "Z" => 2,
                    _ => continue,
                };
                if let Some(pair) = curve_times_values(curve, ticks) {
                    axes[channel] = Some(pair);
                }
            }
            match curve_node_link.label.as_str() {
                "Lcl Translation" => {
                    if let Some(mut sampled) = vec3_track(axes) {
                        for value in &mut sampled.values {
                            for c in value.iter_mut() {
                                *c *= units.world_scale;
                            }
                        }
                        track.translate = Some(sampled);
                    }
                }
                "Lcl Rotation" => {
                    if let Some(sampled) = vec3_track(axes) {
                        track.rotate = Some(RotateTrack::Euler(sampled));
                    }
                }
                "Lcl Scaling" => {
                    if let Some(sampled) = vec3_track(axes) {
                        track.scale = Some(sampled);
                    }
                }
                _ => {}
            }
        }
        if !track.is_empty() {
            nodes[index].track = Some(track);
            animated = true;
        }
    }

    if animated {
        let duration = nodes
            .iter()
            .filter_map(|n| n.track.as_ref())
            .fold(0.0f32, |end, track| end.max(track.end()));
        model.animation = Some(Animation { duration, nodes, part_node });
    }

    Ok(model)
}

/// Hand-built ASCII FBX documents used by this module's tests and by the
/// engine's end-to-end render test.
///
/// Keeping them here means the text fixtures and the parser that consumes them
/// live in one file, and the engine test does not have to duplicate an FBX
/// writer just to prove that an animated model reaches pixels.
#[cfg(test)]
pub(crate) mod fixtures {
    /// Wrap a body and a connection list in a minimal but valid ASCII FBX.
    pub(crate) fn ascii_fbx(body: &str, connections: &str) -> Vec<u8> {
        let text = format!(
            "; FBX 7.4.0 project file\n\
             FBXHeaderExtension:  {{\n  FBXHeaderVersion: 1003\n  FBXVersion: 7400\n}}\n\
             GlobalSettings:  {{\n  Version: 1000\n  Properties70:  {{\n\
             \x20   P: \"UpAxis\", \"int\", \"Integer\", \"\",{up}\n\
             \x20   P: \"UnitScaleFactor\", \"double\", \"Number\", \"\",1\n\
             \x20   P: \"UnitTime\", \"double\", \"Number\", \"\",46186158000\n  }}\n}}\n\
             Objects:  {{\n{body}}}\n\
             Connections:  {{\n{connections}}}\n",
            body = body,
            connections = connections,
            up = 1,
        );
        text.into_bytes()
    }

    /// A one-triangle `Geometry` record with normals and UVs.
    pub(crate) fn triangle_geometry(id: i64, name: &str) -> String {
        format!(
            "  Geometry: {id}, \"Geometry::{name}\", \"Mesh\" {{\n\
             \x20   Vertices: *9 {{ a: 0,0,0, 1,0,0, 0,1,0 }}\n\
             \x20   PolygonVertexIndex: *3 {{ a: 0,1,-3 }}\n\
             \x20   LayerElementNormal: 0 {{\n\
             \x20     MappingInformationType: \"ByPolygonVertex\"\n\
             \x20     ReferenceInformationType: \"Direct\"\n\
             \x20     Normals: *9 {{ a: 0,0,1, 0,0,1, 0,0,1 }} }}\n\
             \x20   LayerElementUV: 0 {{\n\
             \x20     MappingInformationType: \"ByPolygonVertex\"\n\
             \x20     ReferenceInformationType: \"Direct\"\n\
             \x20     UV: *6 {{ a: 0,0, 1,0, 0,1 }} }}\n  }}\n"
        )
    }

    /// A single `Model` record with the given `Properties70` body.
    pub(crate) fn cube_model(id: i64, props: &str) -> String {
        format!(
            "  Model: {id}, \"Model::Cube\", \"Mesh\" {{\n\
             \x20   Properties70:  {{\n{props}\x20   }} }}\n"
        )
    }

    /// A triangle that slides one metre to the right over one second.
    ///
    /// The mesh spans x -100..0 cm, so it starts left of the frame centre and
    /// ends right of it. The engine render test measures exactly that.
    pub(crate) fn animated_triangle() -> Vec<u8> {
        let geometry = "  Geometry: 200, \"Geometry::Slide\", \"Mesh\" {\n\
             \x20   Vertices: *9 { a: -100,0,0, 0,0,0, -100,100,0 }\n\
             \x20   PolygonVertexIndex: *3 { a: 0,1,-3 }\n\
             \x20   LayerElementNormal: 0 {\n\
             \x20     MappingInformationType: \"ByPolygonVertex\"\n\
             \x20     ReferenceInformationType: \"Direct\"\n\
             \x20     Normals: *9 { a: 0,0,1, 0,0,1, 0,0,1 } } }\n";
        let body = format!(
            "  Model: 100, \"Model::Slide\", \"Mesh\" {{\n  }}\n\
             \x20 AnimationCurveNode: 400, \"AnimCurveNode::T\", \"\" {{\n  }}\n\
             \x20 AnimationCurve: 500, \"AnimCurve::\", \"\" {{\n\
             \x20   KeyTime: *2 {{ a: 0, 46186158000 }}\n\
             \x20   KeyValueFloat: *2 {{ a: 0, 100 }} }}\n\
             {geometry}"
        );
        ascii_fbx(
            &body,
            "C: \"OO\",200,100\n\
             C: \"OP\",400,100, \"Lcl Translation\"\n\
             C: \"OP\",500,400, \"d|X\"\n",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    #[test]
    fn fbx_geometry_becomes_a_part_with_normals_and_uvs() {
        let body = format!(
            "{}{}",
            cube_model(
                100,
                "     P: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",10,20,30\n\
                 \x20    P: \"Lcl Rotation\", \"Lcl Rotation\", \"\", \"A\",0,90,0\n\
                 \x20    P: \"Lcl Scaling\", \"Lcl Scaling\", \"\", \"A\",1,1,1\n"
            ),
            triangle_geometry(200, "CubeMesh")
        );
        let bytes = ascii_fbx(&body, "C: \"OO\",200,100\n");
        let model = parse_fbx_model(&bytes).expect("simple FBX should parse");
        assert_eq!(model.parts.len(), 1);
        let part = &model.parts[0];
        assert_eq!(part.mesh.triangle_count(), 1);
        assert_eq!(part.mesh.vertices.len(), 3);
        assert_eq!(part.mesh.vertices[1].position, Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(part.mesh.vertices[2].uv, [0.0, 1.0]);
        assert!((part.mesh.vertices[0].normal.z - 1.0).abs() < 1e-6);
        // Translation is centimetres scaled to metres.
        assert!((part.world.0[0][3] - 0.1).abs() < 1e-5);
        assert!((part.world.0[1][3] - 0.2).abs() < 1e-5);
        assert!((part.world.0[2][3] - 0.3).abs() < 1e-5);
        assert!(!model.is_animated());
    }

    #[test]
    fn a_z_up_file_is_rotated_into_y_up() {
        let body = format!(
            "{}{}",
            cube_model(
                100,
                "     P: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",0,0,10\n",
            ),
            triangle_geometry(200, "CubeMesh")
        );
        let bytes = ascii_fbx(&body, "C: \"OO\",200,100\n");
        let text = String::from_utf8(bytes)
            .unwrap()
            .replace("\"UpAxis\", \"int\", \"Integer\", \"\",1", "\"UpAxis\", \"int\", \"Integer\", \"\",2");
        let model = parse_fbx_model(text.as_bytes()).expect("Z-up FBX should parse");
        let world = model.parts[0].world;
        // FBX +Z (10 cm up) becomes Noda +Y (0.1 m up).
        assert!(world.0[0][3].abs() < 1e-5, "{world:?}");
        assert!((world.0[1][3] - 0.1).abs() < 1e-5, "{world:?}");
        assert!(world.0[2][3].abs() < 1e-5, "{world:?}");
    }

    #[test]
    fn a_parent_model_moves_its_child_geometry() {
        let body = format!(
            "  Model: 100, \"Model::Empty\", \"Null\" {{\n\
             \x20   Properties70:  {{ P: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",0,100,0 }} }}\n\
             {}{}",
            cube_model(101, ""),
            triangle_geometry(200, "CubeMesh")
        );
        let bytes = ascii_fbx(&body, "C: \"OO\",200,101\nC: \"OO\",101,100\n");
        let model = parse_fbx_model(&bytes).expect("nested FBX should parse");
        assert_eq!(model.parts.len(), 1);
        // The empty has no geometry, so it contributes no part, but its 100 cm
        // lift still moves the child mesh up by one metre.
        assert!((model.parts[0].world.0[1][3] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn per_polygon_materials_split_into_separate_parts() {
        let geometry = "  Geometry: 200, \"Geometry::Two\", \"Mesh\" {\n\
             \x20   Vertices: *12 { a: 0,0,0, 1,0,0, 0,1,0, 1,1,0 }\n\
             \x20   PolygonVertexIndex: *6 { a: 0,1,-3, 1,3,-4 }\n\
             \x20   LayerElementMaterial: 0 {\n\
             \x20     MappingInformationType: \"ByPolygon\"\n\
             \x20     ReferenceInformationType: \"IndexToDirect\"\n\
             \x20     Materials: *2 { a: 0,1 } } }\n";
        let body = format!(
            "  Model: 100, \"Model::Two\", \"Mesh\" {{\n  }}\n\
             \x20 Material: 300, \"Material::Red\", \"\" {{\n\
             \x20   Properties70: {{ P: \"DiffuseColor\", \"Color\", \"\", \"A\",1,0,0 }} }}\n\
             \x20 Material: 301, \"Material::Blue\", \"\" {{\n\
             \x20   Properties70: {{ P: \"DiffuseColor\", \"Color\", \"\", \"A\",0,0,1 }} }}\n\
             {geometry}"
        );
        let bytes = ascii_fbx(&body, "C: \"OO\",200,100\nC: \"OO\",300,100\nC: \"OO\",301,100\n");
        let model = parse_fbx_model(&bytes).expect("multi-material FBX should parse");
        assert_eq!(model.parts.len(), 2);
        assert_eq!(model.parts[0].material.name, "Red");
        assert!((model.parts[0].material.base_color[0] - 1.0).abs() < 1e-6);
        assert_eq!(model.parts[1].material.name, "Blue");
        assert!((model.parts[1].material.base_color[2] - 1.0).abs() < 1e-6);
        assert_eq!(model.parts[0].mesh.triangle_count(), 1);
        assert_eq!(model.parts[1].mesh.triangle_count(), 1);
    }

    #[test]
    fn transform_curves_produce_a_sampled_animation() {
        let body = format!(
            "{}{}\
             \x20 AnimationCurveNode: 400, \"AnimCurveNode::T\", \"\" {{\n  }}\n\
             \x20 AnimationCurve: 500, \"AnimCurve::\", \"\" {{\n\
             \x20   KeyTime: *2 {{ a: 0, 46186158000 }}\n\
             \x20   KeyValueFloat: *2 {{ a: 0, 100 }} }}\n",
            cube_model(100, ""),
            triangle_geometry(200, "CubeMesh")
        );
        let bytes = ascii_fbx(
            &body,
            "C: \"OO\",200,100\n\
             C: \"OP\",400,100, \"Lcl Translation\"\n\
             C: \"OP\",500,400, \"d|X\"\n",
        );
        let model = parse_fbx_model(&bytes).expect("animated FBX should parse");
        assert!(model.is_animated());
        assert!((model.duration() - 1.0).abs() < 1e-4, "{}", model.duration());
        // At t = 0 the model is at the origin, at t = 1 it is 100 cm = 1 m out.
        assert!(model.part_world(0, 0.0).0[0][3].abs() < 1e-5);
        assert!((model.part_world(0, 1.0).0[0][3] - 1.0).abs() < 1e-5);
        // Halfway is a linear 0.5 m.
        assert!((model.part_world(0, 0.5).0[0][3] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn loading_from_disk_names_the_model_and_hits_the_cache() {
        let dir = std::env::temp_dir().join(format!("noda-fbx-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cube.fbx");
        let body = format!(
            "{}{}",
            cube_model(100, ""),
            triangle_geometry(200, "CubeMesh")
        );
        std::fs::write(&path, ascii_fbx(&body, "C: \"OO\",200,100\n")).unwrap();

        let first = super::super::import::load_model(&path).expect("FBX should load from disk");
        // The file stem names the model, so a 3D Scene include/exclude list can
        // match it before the user renames the node.
        assert_eq!(first.name, "cube");
        let second = super::super::import::load_model(&path).expect("second load");
        assert!(
            std::sync::Arc::ptr_eq(&first, &second),
            "an unchanged file must not be re-parsed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_without_geometry_is_rejected_clearly() {
        let bytes = ascii_fbx("  Model: 100, \"Model::Empty\", \"Null\" {\n  }\n", "");
        let err = parse_fbx_model(&bytes).unwrap_err();
        assert!(err.contains("no polygon geometry"), "{err}");
    }

    #[test]
    fn garbage_bytes_do_not_panic() {
        assert!(parse_fbx_model(b"Kaydara FBX Binary  \x00\x1a\x00junk").is_err());
        assert!(parse_fbx_model(b"nope").is_err());
    }
}
