//! Alembic (`.abc`) import: the Ogawa container and the AbcCoreOgawa schema.
//!
//! Alembic is a scene-cache format, not a model format: it stores an object
//! tree whose nodes carry sampled property arrays, and it is written through
//! Ogawa, a page-oriented container that is essentially a tree of
//! length-prefixed blobs. There is no header describing the schema, so the
//! layout has to be read structurally:
//!
//! * **Container.** A 16-byte header (`"Ogawa"`, a frozen flag, a big-endian
//!   version, a little-endian root offset) followed by groups. A group is a
//!   `uint64` child count and that many `uint64` offsets; the top bit of an
//!   offset marks a leaf blob rather than a nested group, and a zero offset is
//!   an empty slot. A blob is a `uint64` byte count followed by the bytes.
//! * **Archive.** The root group holds six children: archive version, file
//!   version, the top object, the archive metadata string, the time-sampling
//!   table and the indexed-metadata table.
//! * **Objects.** Every object group holds a property group first, its child
//!   objects next, and a table of child names last, followed by a 32-byte hash
//!   of that table which is skipped.
//! * **Properties.** A property header is a bit-packed `uint32` (type, size
//!   hint, POD type, extent, flags, metadata index) followed by up to four
//!   numbers, a name and optional inline metadata. The size hint is what keeps
//!   headers small: it says whether the following numbers are 1, 2 or 4 bytes
//!   wide, and the same hint applies to all of them.
//! * **Samples.** A scalar property stores one blob per sample; an array
//!   property stores `[data, dimensions]` pairs. Every sample blob starts with
//!   a 16-byte key that has to be skipped, and an array's element count follows
//!   from the payload length and the property's extent when no dimensions are
//!   stored.
//!
//! Two schemas are interpreted: `AbcGeom_PolyMesh_v1` (P, `.faceIndices`,
//! `.faceCounts`, plus `N` / `uv` when present) and `AbcGeom_Xform_v3` (the
//! `.xform` compound's `.vals` matrix, which carries the animation).
//!
//! Alembic is unitless, so the numbers are used as Noda units with no scaling.
//! Points animation, topology changes, materials, curves and cameras are out of
//! scope: a deforming mesh imports at its first sample.
//!
//! Matrices need transposing. Alembic's `M44d` is row-major and multiplies
//! row vectors, so its translation lives in the last row; Noda's `Mat4` puts it
//! in the last column of a column-vector product.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use super::math::{Mat4, Vec3};
use super::material::PbrMaterial;
use super::mesh::{Mesh, MeshVertex};
use super::model::{AnimNode, Animation, MatrixTrack, Model, ModelPart, PartAnim};

/// Top bit of a child offset: set for a leaf blob, clear for a nested group.
const DATA_BIT: u64 = 1 << 63;

/// Byte count of the key that prefixes every sampled blob.
const SAMPLE_KEY: usize = 16;

/// A guarded reader over the whole file.
struct Container<'a> {
    bytes: &'a [u8],
}

impl<'a> Container<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.len() < 16 || &bytes[..5] != b"Ogawa" {
            return Err("not an Alembic file (missing the Ogawa header)".into());
        }
        let version = u16::from_be_bytes([bytes[6], bytes[7]]);
        if version != 1 {
            return Err(format!("Ogawa container version {version} is not supported"));
        }
        Ok(Container { bytes })
    }

    fn root(&self) -> Result<u64, String> {
        u64_at(self.bytes, 8)
    }

    /// Child offsets of the group at `pos`, with the data bit still attached.
    fn group(&self, pos: u64) -> Result<Vec<u64>, String> {
        let at = pos as usize;
        let count = u64_at(self.bytes, at)? as usize;
        // A corrupt count must not reserve gigabytes; the file cannot hold
        // more offsets than it has bytes.
        let remaining = self.bytes.len().saturating_sub(at + 8);
        if count > remaining / 8 {
            return Err(format!("group at {pos} declares {count} children, which cannot fit"));
        }
        let mut children = Vec::with_capacity(count);
        for i in 0..count {
            children.push(u64_at(self.bytes, at + 8 + i * 8)?);
        }
        Ok(children)
    }

    /// Bytes of a leaf blob. An empty slot reads as an empty slice.
    fn blob(&self, child: u64) -> Result<&'a [u8], String> {
        if child == 0 {
            return Ok(&[]);
        }
        let at = (child & !DATA_BIT) as usize;
        let size = u64_at(self.bytes, at)? as usize;
        self.bytes
            .get(at + 8..at + 8 + size)
            .ok_or_else(|| format!("blob at {at} runs past the end of the file"))
    }

    fn is_data(child: u64) -> bool {
        child & DATA_BIT != 0
    }
}

fn u64_at(bytes: &[u8], at: usize) -> Result<u64, String> {
    let raw: [u8; 8] = bytes
        .get(at..at + 8)
        .ok_or_else(|| format!("read of 8 bytes at {at} runs past the end of the file"))?
        .try_into()
        .unwrap();
    Ok(u64::from_le_bytes(raw))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, String> {
    let raw: [u8; 4] = bytes
        .get(at..at + 4)
        .ok_or_else(|| format!("read of 4 bytes at {at} runs past the end of the file"))?
        .try_into()
        .unwrap();
    Ok(u32::from_le_bytes(raw))
}

fn f64_at(bytes: &[u8], at: usize) -> Result<f64, String> {
    let raw: [u8; 8] = bytes
        .get(at..at + 8)
        .ok_or_else(|| format!("read of 8 bytes at {at} runs past the end of the file"))?
        .try_into()
        .unwrap();
    Ok(f64::from_le_bytes(raw))
}

/// Width in bytes of each Alembic POD type.
///
/// The ids are Alembic's `PlainOldData` enum: bool, then the integer widths,
/// then the floats. `None` for the string and unknown types, which the reader
/// skips.
fn pod_size(pod: u8) -> Option<usize> {
    match pod {
        0..=2 => Some(1),
        3 | 4 => Some(2),
        5 | 6 => Some(4),
        7 | 8 => Some(8),
        9 => Some(2),
        10 => Some(4),
        11 => Some(8),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Headers
// ---------------------------------------------------------------------------

/// One property header, decoded from its packed word.
#[derive(Clone, Debug, Default)]
struct Header {
    /// 0 compound, 1 scalar, 2 array.
    kind: u32,
    pod: u8,
    extent: u32,
    /// `nextSampleIndex`, i.e. how many samples the property stores.
    samples: u32,
    name: String,
}

impl Header {
    /// Whether the property stores a single value per sample rather than an
    /// array. Compound properties carry no samples at all.
    fn is_scalar(&self) -> bool {
        self.kind == 1
    }
}

/// Read a number that the header's size hint may have narrowed.
fn hinted(bytes: &[u8], at: &mut usize, hint: u32) -> Result<u32, String> {
    match hint {
        0 => {
            let v = *bytes
                .get(*at)
                .ok_or_else(|| "property header runs past its table".to_string())?;
            *at += 1;
            Ok(v as u32)
        }
        1 => {
            let raw: [u8; 2] = bytes
                .get(*at..*at + 2)
                .ok_or_else(|| "property header runs past its table".to_string())?
                .try_into()
                .unwrap();
            *at += 2;
            Ok(u16::from_le_bytes(raw) as u32)
        }
        _ => {
            let v = u32_at(bytes, *at)?;
            *at += 4;
            Ok(v)
        }
    }
}

/// Decode `count` property headers from a property group's header table.
fn read_property_headers(table: &[u8], count: usize) -> Vec<Header> {
    let mut at = 0usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if at + 4 > table.len() {
            break;
        }
        let Ok(info) = u32_at(table, at) else { break };
        at += 4;
        let mut header = Header {
            kind: info & 0x3,
            pod: ((info >> 4) & 0xf) as u8,
            extent: (info >> 12) & 0xff,
            ..Default::default()
        };
        let hint = (info >> 2) & 0x3;
        let has_first_last = info & 0x200 != 0;
        let has_time_sampling = info & 0x100 != 0;
        let meta_index = (info >> 20) & 0xff;
        // A compound property has no samples, so it carries only a name.
        if header.kind != 0 {
            let Ok(samples) = hinted(table, &mut at, hint) else { break };
            header.samples = samples;
            if has_first_last {
                // The first/last changed indices are only a caching hint for
                // the writer; the samples themselves are what matter.
                if hinted(table, &mut at, hint).is_err() || hinted(table, &mut at, hint).is_err() {
                    break;
                }
            }
            if has_time_sampling && hinted(table, &mut at, hint).is_err() {
                break;
            }
        }
        let Ok(name_len) = hinted(table, &mut at, hint) else { break };
        let Some(name) = table.get(at..at + name_len as usize) else { break };
        header.name = String::from_utf8_lossy(name).into_owned();
        at += name_len as usize;
        if meta_index == 0xff {
            // Inline metadata: a length and that many bytes, which this reader
            // does not need but must step over.
            let Ok(size) = u32_at(table, at) else { break };
            at += 4 + size as usize;
        }
        out.push(header);
    }
    out
}

/// Decode the child-name table of an object group.
fn read_object_names(table: &[u8], count: usize) -> Vec<String> {
    // The table ends with a 32-byte hash of the names themselves.
    let end = table.len().saturating_sub(32);
    let mut at = 0usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if at + 5 > end {
            break;
        }
        let Ok(name_len) = u32_at(table, at) else { break };
        at += 4;
        let Some(name) = table.get(at..at + name_len as usize) else { break };
        out.push(String::from_utf8_lossy(name).into_owned());
        at += name_len as usize;
        let Some(&meta) = table.get(at) else { break };
        at += 1;
        if meta == 0xff {
            let Ok(size) = u32_at(table, at) else { break };
            at += 4 + size as usize;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Object tree
// ---------------------------------------------------------------------------

/// One property: its header plus the offsets of its sample groups.
#[derive(Clone, Debug)]
struct Property {
    header: Header,
    children: Vec<u64>,
    /// Sub-properties of a compound property, keyed by name.
    nested: HashMap<String, Property>,
}

impl Property {
    /// Look a sub-property up, descending through compounds.
    fn find(&self, name: &str) -> Option<&Property> {
        if self.header.name == name {
            return Some(self);
        }
        self.nested.get(name).or_else(|| {
            self.nested.values().find_map(|child| child.find(name))
        })
    }

    /// The property that actually holds samples.
    ///
    /// A geometry parameter such as `uv` or `N` is a compound wrapping a
    /// `.vals` array, while a plain property is already the sampled one.
    fn sampled(&self) -> &Property {
        self.find(".vals").unwrap_or(self)
    }
}

/// One object of the Alembic tree.
#[derive(Clone, Debug, Default)]
struct Object {
    name: String,
    properties: Vec<Property>,
    children: Vec<Object>,
}

impl Object {
    fn property(&self, name: &str) -> Option<&Property> {
        self.properties
            .iter()
            .find_map(|property| property.find(name))
    }
}

/// Read the object at `offset`, recursing into its children.
fn read_object(container: &Container, offset: u64, name: String, depth: usize) -> Object {
    let mut object = Object { name, ..Default::default() };
    if depth > 64 || Container::is_data(offset) {
        return object;
    }
    let Ok(children) = container.group(offset) else { return object };
    // A leaf object still has a property group and a name table, so anything
    // shorter than two children is not an object at all.
    if children.len() < 2 {
        return object;
    }
    if let Ok(properties) = container.group(children[0]) {
        if properties.len() >= 2 {
            let table = container.blob(properties[properties.len() - 1]).unwrap_or(&[]);
            let headers = read_property_headers(table, properties.len() - 1);
            for (header, &child) in headers.into_iter().zip(&properties) {
                object.properties.push(read_property(container, header, child, depth + 1));
            }
        }
    }
    let table = container.blob(children[children.len() - 1]).unwrap_or(&[]);
    let names = read_object_names(table, children.len().saturating_sub(2));
    for (index, &child) in children[1..children.len() - 1].iter().enumerate() {
        let name = names.get(index).cloned().unwrap_or_default();
        object
            .children
            .push(read_object(container, child, name, depth + 1));
    }
    object
}

fn read_property(container: &Container, header: Header, offset: u64, depth: usize) -> Property {
    let mut property = Property { header, children: Vec::new(), nested: HashMap::new() };
    if depth > 64 || Container::is_data(offset) {
        return property;
    }
    let Ok(children) = container.group(offset) else { return property };
    if property.header.kind == 0 {
        if children.len() >= 2 {
            let table = container.blob(children[children.len() - 1]).unwrap_or(&[]);
            let headers = read_property_headers(table, children.len() - 1);
            for (header, &child) in headers.into_iter().zip(&children) {
                let nested = read_property(container, header, child, depth + 1);
                property.nested.insert(nested.header.name.clone(), nested);
            }
        }
    } else {
        property.children = children;
    }
    property
}

// ---------------------------------------------------------------------------
// Sample payloads
// ---------------------------------------------------------------------------

/// Bytes of one array sample, with the 16-byte key removed.
fn array_payload<'a>(container: &'a Container, property: &Property) -> &'a [u8] {
    // Arrays store `[data, dimensions]` per sample; only the first sample is
    // read, so the data blob is always the first child.
    let Some(&child) = property.children.first() else {
        return &[];
    };
    let blob = container.blob(child).unwrap_or(&[]);
    blob.get(SAMPLE_KEY..).unwrap_or(&[])
}

/// Floats of a float32 array property, one row of `extent` per element.
fn read_vec3_array(container: &Container, property: &Property) -> Vec<[f32; 3]> {
    let payload = array_payload(container, property);
    let stride = pod_size(property.header.pod).unwrap_or(4) * property.header.extent.max(1) as usize;
    if stride == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(payload.len() / stride);
    for row in payload.chunks_exact(stride) {
        let read = |component: usize| -> f32 {
            row.get(component * 4..component * 4 + 4)
                .and_then(|raw| raw.try_into().ok())
                .map(f32::from_le_bytes)
                .unwrap_or(0.0)
        };
        out.push([read(0), read(1), read(2)]);
    }
    out
}

/// Integers of an int32 array property.
fn read_int_array(container: &Container, property: &Property) -> Vec<u32> {
    let payload = array_payload(container, property);
    let stride = pod_size(property.header.pod).unwrap_or(4) * property.header.extent.max(1) as usize;
    if stride == 0 {
        return Vec::new();
    }
    payload
        .chunks_exact(stride)
        .filter_map(|row| {
            let raw: [u8; 4] = row.get(0..4)?.try_into().ok()?;
            Some(i32::from_le_bytes(raw).max(0) as u32)
        })
        .collect()
}

/// A 4×4 matrix from a float64 sample, transposed into Noda's convention.
fn read_matrix(container: &Container, property: &Property, sample: usize) -> Option<Mat4> {
    let blob = container.blob(*property.children.get(sample)?).ok()?;
    let body = blob.get(SAMPLE_KEY..)?;
    if body.len() < 128 {
        return None;
    }
    let mut m = [[0.0f32; 4]; 4];
    for row in 0..4 {
        for col in 0..4 {
            let value = f64_at(body, (row * 4 + col) * 8).ok()? as f32;
            // Alembic multiplies row vectors, so its row `r` becomes Noda's
            // column `r`.
            m[col][row] = value;
        }
    }
    Some(Mat4::from_rows(m))
}

/// First sample of a scalar property as a bool, for `visible`.
fn read_bool(container: &Container, property: &Property) -> Option<bool> {
    if !property.header.is_scalar() {
        return None;
    }
    let blob = container.blob(*property.children.first()?).ok()?;
    blob.get(SAMPLE_KEY).map(|&byte| byte != 0)
}

// ---------------------------------------------------------------------------
// Archive
// ---------------------------------------------------------------------------

struct Archive {
    top: u64,
    /// Samples per second, from the archive metadata.
    fps: f32,
}

fn open_archive(container: &Container) -> Result<Archive, String> {
    let root = container.root()?;
    let children = container.group(root)?;
    if children.len() < 3 {
        return Err("Alembic root group is missing its object tree".into());
    }
    let metadata = container.blob(*children.get(3).unwrap_or(&0)).unwrap_or(&[]);
    // The metadata blob is a length-prefixed string of `key=value;` pairs.
    let text = if metadata.len() >= 4 {
        let len = u32_at(metadata, 0).unwrap_or(0) as usize;
        let body = metadata.get(4..4 + len).unwrap_or(&[]);
        String::from_utf8_lossy(body).into_owned()
    } else {
        String::new()
    };
    let fps = text
        .split(';')
        .find_map(|pair| pair.strip_prefix("FramesPerTimeUnit="))
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|fps| fps.is_finite() && *fps > 0.0)
        .unwrap_or(24.0);
    Ok(Archive { top: children[2], fps })
}

// ---------------------------------------------------------------------------
// Interpretation
// ---------------------------------------------------------------------------

/// Build the triangle mesh of a polygonal object, if it has one.
fn mesh_of(container: &Container, object: &Object) -> Option<Mesh> {
    let points = object.property("P")?;
    let indices = object.property(".faceIndices")?;
    let counts = object.property(".faceCounts")?;
    let positions = read_vec3_array(container, points);
    let corners = read_int_array(container, indices);
    let sizes = read_int_array(container, counts);
    if positions.is_empty() || sizes.is_empty() {
        return None;
    }
    // Alembic stores a mesh as a flat corner list plus the corner count of each
    // face; polygons are fanned into triangles the same way the OBJ reader does.
    let normals = object
        .property("N")
        .map(|property| read_vec3_array(container, property.sampled()))
        .unwrap_or_default();
    let uvs = object
        .property("uv")
        .map(|property| read_vec3_array(container, property.sampled()))
        .unwrap_or_default();
    let mut mesh = Mesh {
        name: object.name.clone(),
        ..Default::default()
    };
    mesh.vertices = positions
        .iter()
        .enumerate()
        .map(|(i, &position)| MeshVertex {
            position: Vec3::from_array(position),
            normal: normals
                .get(i)
                .map(|&n| Vec3::from_array(n))
                .unwrap_or(Vec3::ZERO),
            uv: uvs.get(i).map(|&uv| [uv[0], uv[1]]).unwrap_or([0.0, 0.0]),
        })
        .collect();
    let mut at = 0usize;
    for size in sizes {
        let size = size as usize;
        if size < 3 || at + size > corners.len() {
            at += size;
            continue;
        }
        let face = &corners[at..at + size];
        for i in 1..size - 1 {
            mesh.indices.push(face[0]);
            mesh.indices.push(face[i]);
            mesh.indices.push(face[i + 1]);
        }
        at += size;
    }
    if mesh.indices.is_empty() {
        return None;
    }
    if normals.is_empty() {
        mesh.recompute_normals();
    }
    Some(mesh)
}

struct Walker<'a> {
    container: &'a Container<'a>,
    fps: f32,
    nodes: Vec<AnimNode>,
    parts: Vec<ModelPart>,
    part_node: Vec<Option<usize>>,
    animated: bool,
}

impl Walker<'_> {
    fn visit(&mut self, object: &Object, parent: Option<usize>, depth: usize) {
        if depth > 64 {
            return;
        }
        let xform = object.property(".xform").and_then(|x| x.find(".vals"));
        let rest = xform
            .and_then(|vals| read_matrix(self.container, vals, 0))
            .unwrap_or(Mat4::IDENTITY);
        let index = self.nodes.len();
        self.nodes.push(AnimNode { rest, parent, track: None });
        if let Some(vals) = xform {
            let samples = vals.children.len();
            if samples > 1 {
                let mut times = Vec::with_capacity(samples);
                let mut values = Vec::with_capacity(samples);
                for sample in 0..samples {
                    let Some(matrix) = read_matrix(self.container, vals, sample) else {
                        continue;
                    };
                    times.push(sample as f32 / self.fps);
                    values.push(matrix);
                }
                if values.len() > 1 {
                    self.nodes[index].track = Some(PartAnim {
                        full: Some(MatrixTrack { times, values }),
                        ..Default::default()
                    });
                    self.animated = true;
                }
            }
        }
        // A mesh can hang off any object, including one that also animates.
        let visible = object
            .property("visible")
            .and_then(|property| read_bool(self.container, property))
            .unwrap_or(true);
        if visible {
            if let Some(mesh) = mesh_of(self.container, object) {
                self.part_node.push(Some(index));
                self.parts.push(ModelPart {
                    mesh,
                    material: PbrMaterial::default(),
                    // Filled in below, once the whole tree is known.
                    world: Mat4::IDENTITY,
                });
            }
        }
        for child in &object.children {
            self.visit(child, Some(index), depth + 1);
        }
    }
}

/// Parse an Alembic file into a model.
pub fn parse_abc(bytes: &[u8]) -> Result<Model, String> {
    let container = Container::open(bytes)?;
    let archive = open_archive(&container)?;
    let top = read_object(&container, archive.top, String::new(), 0);
    if top.properties.is_empty() && top.children.is_empty() {
        return Err("Alembic file has no readable objects".into());
    }
    let mut walker = Walker {
        container: &container,
        fps: archive.fps,
        nodes: Vec::new(),
        parts: Vec::new(),
        part_node: Vec::new(),
        animated: false,
    };
    walker.visit(&top, None, 0);
    if walker.parts.is_empty() {
        return Err(
            "Alembic file contains no polygon meshes (points, curves and cameras are not imported)"
                .into(),
        );
    }
    let mut model = Model {
        name: String::new(),
        parts: walker.parts,
        animation: None,
    };
    let animation = Animation {
        duration: walker
            .nodes
            .iter()
            .filter_map(|node| node.track.as_ref())
            .fold(0.0f32, |end, track| end.max(track.end())),
        nodes: walker.nodes,
        part_node: walker.part_node,
    };
    // Bake the rest pose so a static render agrees with frame zero.
    for (part, node) in animation.part_node.iter().enumerate() {
        if let Some(node) = node {
            model.parts[part].world = animation.world(*node, 0.0);
        }
    }
    if walker.animated {
        model.animation = Some(animation);
    }
    Ok(model)
}

/// Load an Alembic file, reusing a cached parse while the file is unchanged.
pub fn load_abc(path: &Path) -> Result<Arc<Model>, String> {
    let key = super::import::canonical(path);
    super::import::cached(&key, || {
        let bytes =
            fs::read(&key).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut model = parse_abc(&bytes)?;
        if model.name.is_empty() {
            model.name = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        Ok(model)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal Ogawa writer, so the tests build a real container instead of
    /// hand-assembling offsets.
    ///
    /// Blobs and groups are appended as they are created, which means every
    /// child is written before its parent and each offset is final by the time
    /// the parent needs it.
    struct Writer {
        bytes: Vec<u8>,
    }

    impl Writer {
        fn new() -> Self {
            // "Ogawa", the frozen byte, version 1 big-endian, then a root
            // offset that `finish` patches in.
            let mut bytes = b"Ogawa".to_vec();
            bytes.push(0xff);
            bytes.extend_from_slice(&1u16.to_be_bytes());
            bytes.extend_from_slice(&0u64.to_le_bytes());
            Writer { bytes }
        }

        fn blob(&mut self, payload: &[u8]) -> u64 {
            let at = self.bytes.len() as u64;
            self.bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
            self.bytes.extend_from_slice(payload);
            at | DATA_BIT
        }

        fn group(&mut self, children: &[u64]) -> u64 {
            let at = self.bytes.len() as u64;
            self.bytes.extend_from_slice(&(children.len() as u64).to_le_bytes());
            for child in children {
                self.bytes.extend_from_slice(&child.to_le_bytes());
            }
            at
        }

        fn finish(mut self, root: u64) -> Vec<u8> {
            self.bytes[8..16].copy_from_slice(&root.to_le_bytes());
            self.bytes
        }
    }

    /// A property header that uses the widest size hint, so every number is a
    /// `u32` and the tests can spell them out.
    fn header(kind: u32, pod: u8, extent: u32, samples: u32, name: &str) -> Vec<u8> {
        let mut info = kind | (2 << 2) | ((pod as u32) << 4) | (extent << 12);
        if kind != 0 {
            // Scalar and array properties always carry a time-sampling index.
            info |= 0x100;
        }
        let mut out = info.to_le_bytes().to_vec();
        if kind != 0 {
            out.extend_from_slice(&samples.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out.extend_from_slice(&(name.len() as u32).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out
    }

    fn with_key(body: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; SAMPLE_KEY];
        out.extend_from_slice(body);
        out
    }

    fn floats(values: &[[f32; 3]]) -> Vec<u8> {
        let mut body = Vec::new();
        for row in values {
            for value in row {
                body.extend_from_slice(&value.to_le_bytes());
            }
        }
        with_key(&body)
    }

    fn ints(values: &[i32]) -> Vec<u8> {
        let mut body = Vec::new();
        for value in values {
            body.extend_from_slice(&value.to_le_bytes());
        }
        with_key(&body)
    }

    /// An array property: a data blob plus the empty dimensions slot.
    fn array_property(w: &mut Writer, payload: &[u8]) -> u64 {
        let data = w.blob(payload);
        w.group(&[data, 0])
    }

    /// A one-triangle mesh object, as a property group.
    fn mesh_properties(w: &mut Writer) -> u64 {
        let points = array_property(
            w,
            &floats(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
        );
        let corners = array_property(w, &ints(&[0, 1, 2]));
        let counts = array_property(w, &ints(&[3]));
        let mut table = Vec::new();
        table.extend_from_slice(&header(2, 10, 3, 1, "P"));
        table.extend_from_slice(&header(2, 6, 1, 1, ".faceIndices"));
        table.extend_from_slice(&header(2, 6, 1, 1, ".faceCounts"));
        let table = w.blob(&table);
        w.group(&[points, corners, counts, table])
    }

    /// A `.xform` compound holding `count` identity-plus-translation samples.
    fn xform_properties(w: &mut Writer, offsets: &[f64]) -> u64 {
        let mut samples = Vec::new();
        for offset in offsets {
            let mut body = Vec::new();
            // Alembic stores row-vector matrices, so the translation is the
            // last row.
            let rows = [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [*offset, 0.0, 0.0, 1.0],
            ];
            for row in rows {
                for value in row {
                    body.extend_from_slice(&value.to_le_bytes());
                }
            }
            samples.push(w.blob(&with_key(&body)));
        }
        // A scalar property's group holds one child per sample and nothing
        // else; the header table belongs to the enclosing compound.
        let vals = w.group(&samples);
        let mut table = Vec::new();
        table.extend_from_slice(&header(1, 11, 16, offsets.len() as u32, ".vals"));
        let table = w.blob(&table);
        w.group(&[vals, table])
    }

    /// Name table for an object's children, padded with the 32-byte hash the
    /// reader skips.
    fn names(w: &mut Writer, children: &[&str]) -> u64 {
        let mut body = Vec::new();
        for name in children {
            body.extend_from_slice(&(name.len() as u32).to_le_bytes());
            body.extend_from_slice(name.as_bytes());
            body.push(0);
        }
        body.extend_from_slice(&[0u8; 32]);
        w.blob(&body)
    }

    /// Wrap a top object into a file with a valid archive header.
    fn archive(mut w: Writer, top: u64) -> Vec<u8> {
        let version = w.blob(&0i32.to_le_bytes());
        let file_version = w.blob(&10_000i32.to_le_bytes());
        let metadata = {
            let text = b"FramesPerTimeUnit=24.000000;";
            let mut body = (text.len() as u32).to_le_bytes().to_vec();
            body.extend_from_slice(text);
            w.blob(&body)
        };
        let times = w.blob(&[]);
        let indexed = w.blob(&[]);
        let root = w.group(&[version, file_version, top, metadata, times, indexed]);
        w.finish(root)
    }

    #[test]
    fn a_one_triangle_mesh_parses() {
        let mut w = Writer::new();
        let properties = mesh_properties(&mut w);
        let table = names(&mut w, &[]);
        let top = w.group(&[properties, table]);
        let model = parse_abc(&archive(w, top)).expect("a valid container should parse");

        assert_eq!(model.parts.len(), 1);
        let part = &model.parts[0];
        assert_eq!(part.mesh.triangle_count(), 1);
        assert_eq!(part.mesh.vertices[1].position.x, 1.0);
        // No `N` array in the file, so the reader fills normals in from the
        // faces instead of leaving them at zero.
        assert!((part.mesh.vertices[0].normal.length() - 1.0).abs() < 1.0e-5);
        assert!(!model.is_animated());
    }

    #[test]
    fn an_xform_vals_array_becomes_a_matrix_track() {
        let mut w = Writer::new();
        let xform = xform_properties(&mut w, &[0.0, 2.0]);
        let mut table = Vec::new();
        table.extend_from_slice(&header(0, 0, 0, 0, ".xform"));
        let table = w.blob(&table);
        let properties = w.group(&[xform, table]);
        let mesh_props = mesh_properties(&mut w);
        let mesh_names = names(&mut w, &[]);
        let mesh = w.group(&[mesh_props, mesh_names]);
        let names = names(&mut w, &["mesh"]);
        let top = w.group(&[properties, mesh, names]);
        let model = parse_abc(&archive(w, top)).expect("xform plus mesh should parse");

        assert_eq!(model.parts.len(), 1);
        assert!(model.is_animated(), "two .vals samples must animate the node");
        // Samples are one frame apart at 24 fps.
        assert!(
            (model.duration() - 1.0 / 24.0).abs() < 1.0e-6,
            "{}",
            model.duration()
        );
        assert_eq!(model.part_world(0, 0.0).0[0][3], 0.0);
        assert!((model.part_world(0, 1.0).0[0][3] - 2.0).abs() < 1.0e-5);
    }

    #[test]
    fn a_file_that_is_not_ogawa_is_rejected_clearly() {
        let err = parse_abc(b"HDF\x0d\x0a\x1a\x0a and then some").unwrap_err();
        assert!(err.contains("Ogawa"), "{err}");
        let err = parse_abc(b"").unwrap_err();
        assert!(err.contains("Ogawa"), "{err}");
    }

    #[test]
    fn pod_widths_cover_the_types_the_schema_uses() {
        assert_eq!(pod_size(0), Some(1)); // bool
        assert_eq!(pod_size(6), Some(4)); // int32
        assert_eq!(pod_size(10), Some(4)); // float32
        assert_eq!(pod_size(11), Some(8)); // float64
        assert_eq!(pod_size(200), None);
    }
}
