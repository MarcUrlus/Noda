//! A small, self-contained glTF reader for both the binary and text flavours.
//!
//! Only the subset needed for scene decoration is implemented: triangle
//! primitives with `POSITION`, optional `NORMAL` / `TEXCOORD_0`, indexed or
//! non-indexed geometry, node transforms, glTF's metallic/roughness material
//! with an optional base-colour texture, and node animation. There is no
//! skinning, morphing, KTX2 or Draco.
//!
//! Both encodings share the same JSON schema, so the same structs describe
//! them; the only difference is where the bytes live:
//!
//! * `.glb` — one JSON chunk plus one BIN chunk inside the file.
//! * `.gltf` — JSON on disk, with buffers and images either inline as base64
//!   `data:` URIs or as sibling files resolved relative to the `.gltf`.
//!
//! Animation follows glTF's own model: `animations[].channels` point at a node
//! and a `path` (`translation`, `rotation`, `scale` or `weights`), and each
//! channel reads its keys from a sampler. Times are already in seconds, so
//! they go straight into the sampled tracks in [`super::model`]. A channel
//! *replaces* the value the node was authored with, which is why the node
//! hierarchy is kept instead of being flattened away at parse time.
//!
//! Parsed models are cached by path and modification time, because the scene
//! compiler runs for every viewer frame and a model must not be re-read that
//! often. Editing the file on disk invalidates the cache. A `.gltf` whose
//! external `.bin` changes while the JSON does not will keep serving the
//! cached parse until the `.gltf` itself is touched; that is the price of
//! caching on a single timestamp, and it matches how the app treats image
//! sequences.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;

use super::math::{Mat4, Vec3};
use super::material::PbrMaterial;
use super::mesh::{Mesh, MeshVertex};
use super::model::{AnimNode, Animation, Model, ModelPart, PartAnim, RotateTrack, Vec3Track};
use crate::engine::Image;

const GLB_MAGIC: u32 = 0x4654_6C67; // "glTF"
const JSON_CHUNK: u32 = 0x4E4F_534A; // "JSON"
const BIN_CHUNK: u32 = 0x004E_4942; // "BIN\0"

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Gltf {
    #[serde(default)]
    scenes: Vec<SceneDef>,
    scene: Option<usize>,
    #[serde(default)]
    nodes: Vec<NodeDef>,
    #[serde(default)]
    meshes: Vec<MeshDef>,
    #[serde(default)]
    accessors: Vec<AccessorDef>,
    #[serde(default)]
    buffer_views: Vec<BufferViewDef>,
    #[serde(default)]
    buffers: Vec<BufferDef>,
    #[serde(default)]
    materials: Vec<MaterialDef>,
    #[serde(default)]
    textures: Vec<TextureDef>,
    #[serde(default)]
    images: Vec<ImageDef>,
    #[serde(default)]
    animations: Vec<AnimationDef>,
}

#[derive(Debug, Deserialize)]
struct SceneDef {
    #[serde(default)]
    nodes: Vec<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NodeDef {
    name: Option<String>,
    #[serde(default)]
    children: Vec<usize>,
    mesh: Option<usize>,
    matrix: Option<[f32; 16]>,
    translation: Option<[f32; 3]>,
    rotation: Option<[f32; 4]>,
    scale: Option<[f32; 3]>,
}

#[derive(Debug, Deserialize)]
struct MeshDef {
    #[serde(default)]
    primitives: Vec<PrimitiveDef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrimitiveDef {
    attributes: HashMap<String, usize>,
    indices: Option<usize>,
    material: Option<usize>,
    mode: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccessorDef {
    buffer_view: Option<usize>,
    #[serde(default)]
    byte_offset: usize,
    component_type: u32,
    count: usize,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    normalized: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BufferViewDef {
    /// Index into `buffers`; defaults to the first buffer, which is what a GLB
    /// without an explicit index means.
    buffer: Option<usize>,
    #[serde(default)]
    byte_offset: usize,
    byte_length: usize,
    byte_stride: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BufferDef {
    /// `None` for the GLB BIN chunk, otherwise a `data:` URI or a file path.
    uri: Option<String>,
    #[serde(default)]
    byte_length: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MaterialDef {
    name: Option<String>,
    pbr_metallic_roughness: Option<PbrDef>,
    emissive_factor: Option<[f32; 3]>,
    double_sided: Option<bool>,
    alpha_mode: Option<String>,
    alpha_cutoff: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PbrDef {
    base_color_factor: Option<[f32; 4]>,
    metallic_factor: Option<f32>,
    roughness_factor: Option<f32>,
    base_color_texture: Option<TextureRef>,
}

#[derive(Debug, Deserialize)]
struct TextureRef {
    index: usize,
}

#[derive(Debug, Deserialize)]
struct TextureDef {
    source: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageDef {
    buffer_view: Option<usize>,
    mime_type: Option<String>,
    /// External file path or `data:` URI, used by `.gltf` files that do not
    /// embed their textures in a buffer view.
    uri: Option<String>,
}

/// Where the bytes for buffers and images come from.
///
/// A GLB supplies one buffer (the BIN chunk) and no directory; a `.gltf`
/// supplies a directory and reads its buffers from there.
struct Sources<'a> {
    buffers: &'a [Vec<u8>],
    base_dir: Option<&'a Path>,
}

#[derive(Debug, Deserialize)]
struct AnimationDef {
    #[serde(default)]
    channels: Vec<ChannelDef>,
    #[serde(default)]
    samplers: Vec<SamplerDef>,
}

#[derive(Debug, Deserialize)]
struct ChannelDef {
    sampler: usize,
    target: TargetDef,
}

#[derive(Debug, Deserialize)]
struct TargetDef {
    node: Option<usize>,
    path: String,
}

#[derive(Debug, Deserialize)]
struct SamplerDef {
    input: usize,
    output: usize,
    interpolation: Option<String>,
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, String> {
    let raw: [u8; 4] = bytes
        .get(at..at + 4)
        .ok_or_else(|| "truncated GLB chunk header".to_string())?
        .try_into()
        .unwrap();
    Ok(u32::from_le_bytes(raw))
}

fn component_size(ty: u32) -> Option<usize> {
    match ty {
        5120 | 5121 => Some(1),
        5122 | 5123 => Some(2),
        5124 | 5125 | 5126 => Some(4),
        _ => None,
    }
}

fn component_count(kind: &str) -> usize {
    match kind {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        "MAT4" => 16,
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// URIs: base64 data, percent-encoded paths
// ---------------------------------------------------------------------------

fn base64_value(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Decode standard base64, ignoring padding and whitespace.
///
/// glTF's `data:` URIs use the standard alphabet with `=` padding; a hand
/// written decoder avoids pulling a crate in for one function.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for &c in text.as_bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        let v = base64_value(c)?;
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Bytes behind a `uri`, whether inline (`data:`) or a file next to the model.
fn uri_bytes(uri: &str, base_dir: Option<&Path>) -> Result<Vec<u8>, String> {
    if let Some(rest) = uri.strip_prefix("data:") {
        // `data:<mime>;base64,<payload>`; non-base64 data URIs are legal but
        // never produced by exporters for binary payloads.
        let payload = rest
            .split_once(',')
            .map(|(_, p)| p)
            .ok_or_else(|| "malformed data URI".to_string())?;
        return base64_decode(payload).ok_or_else(|| "bad base64 in data URI".to_string());
    }
    let decoded = percent_decode(uri);
    let path = Path::new(&decoded);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(dir) = base_dir {
        dir.join(path)
    } else {
        return Err(format!("`{decoded}` is an external file but no base directory is known"));
    };
    fs::read(&resolved).map_err(|e| format!("cannot read {}: {e}", resolved.display()))
}

// ---------------------------------------------------------------------------
// Accessors and materials
// ---------------------------------------------------------------------------

/// Read one accessor into rows of floats. Integer component types are
/// converted with glTF's `normalized` scaling when requested.
fn read_accessor(gltf: &Gltf, sources: &Sources, index: usize) -> Result<Vec<Vec<f32>>, String> {
    let acc = gltf
        .accessors
        .get(index)
        .ok_or_else(|| format!("accessor {index} is missing"))?;
    let n = component_count(&acc.kind);
    if n == 0 {
        return Err(format!("unsupported accessor type {}", acc.kind));
    }
    let size = component_size(acc.component_type)
        .ok_or_else(|| format!("unsupported component type {}", acc.component_type))?;
    let view_index = acc
        .buffer_view
        .ok_or_else(|| "sparse accessors are not supported".to_string())?;
    let view = gltf
        .buffer_views
        .get(view_index)
        .ok_or_else(|| format!("buffer view {view_index} is missing"))?;
    let bin: &[u8] = sources
        .buffers
        .get(view.buffer.unwrap_or(0))
        .map(Vec::as_slice)
        .ok_or_else(|| format!("buffer {} is missing", view.buffer.unwrap_or(0)))?;
    let stride = view.byte_stride.unwrap_or(size * n);
    if stride < size * n {
        return Err("accessor stride is smaller than its components".into());
    }
    let base = view
        .byte_offset
        .checked_add(acc.byte_offset)
        .ok_or("accessor offset overflow")?;
    let mut rows = Vec::with_capacity(acc.count);
    for i in 0..acc.count {
        let start = base.checked_add(i * stride).ok_or("accessor offset overflow")?;
        let mut row = Vec::with_capacity(n);
        for c in 0..n {
            let at = start + c * size;
            let raw: &[u8] = bin
                .get(at..at + size)
                .ok_or_else(|| format!("accessor {index} reads past its buffer"))?;
            let value = match acc.component_type {
                5120 => i8::from_le_bytes([raw[0]]) as f32,
                5121 => raw[0] as f32,
                5122 => i16::from_le_bytes([raw[0], raw[1]]) as f32,
                5123 => u16::from_le_bytes([raw[0], raw[1]]) as f32,
                5124 => i32::from_le_bytes(raw.try_into().unwrap()) as f32,
                5125 => u32::from_le_bytes(raw.try_into().unwrap()) as f32,
                5126 => f32::from_le_bytes(raw.try_into().unwrap()),
                _ => unreachable!(),
            };
            let scaled = if acc.normalized {
                match acc.component_type {
                    5120 => (value / 127.0).max(-1.0),
                    5121 => value / 255.0,
                    5122 => (value / 32767.0).max(-1.0),
                    5123 => value / 65535.0,
                    _ => value,
                }
            } else {
                value
            };
            row.push(scaled);
        }
        rows.push(row);
    }
    Ok(rows)
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn decode_image_bytes(bytes: &[u8]) -> Option<Arc<Image>> {
    let decoded = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = (decoded.width() as usize, decoded.height() as usize);
    let px = decoded
        .pixels()
        .map(|p| {
            [
                srgb_to_linear(p[0] as f32 / 255.0),
                srgb_to_linear(p[1] as f32 / 255.0),
                srgb_to_linear(p[2] as f32 / 255.0),
                p[3] as f32 / 255.0,
            ]
        })
        .collect();
    Some(Arc::new(Image {
        w,
        h,
        px,
        channels: Default::default(),
        alpha_state: crate::engine::AlphaState::Premultiplied,
        windows: None,
        deep: None,
    }))
}

fn decode_texture(gltf: &Gltf, sources: &Sources, index: usize) -> Option<Arc<Image>> {
    let texture = gltf.textures.get(index)?;
    let image = gltf.images.get(texture.source?)?;
    if let Some(mime) = &image.mime_type {
        // The bundled `image` decoder is built with PNG/JPEG/WebP support;
        // rejecting anything else here gives a clear silent-skip path.
        if !matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/webp") {
            return None;
        }
    }
    let bytes: Vec<u8> = if let Some(uri) = &image.uri {
        uri_bytes(uri, sources.base_dir).ok()?
    } else {
        let view = gltf.buffer_views.get(image.buffer_view?)?;
        let bin = sources.buffers.get(view.buffer.unwrap_or(0))?;
        bin.get(view.byte_offset..view.byte_offset + view.byte_length)?
            .to_vec()
    };
    decode_image_bytes(&bytes)
}

fn material_at(gltf: &Gltf, sources: &Sources, index: Option<usize>) -> PbrMaterial {
    let Some(def) = index.and_then(|i| gltf.materials.get(i)) else {
        return PbrMaterial::default();
    };
    let pbr = def.pbr_metallic_roughness.as_ref();
    let texture = pbr
        .and_then(|p| p.base_color_texture.as_ref())
        .and_then(|t| decode_texture(gltf, sources, t.index));
    PbrMaterial {
        name: def.name.clone().unwrap_or_default(),
        base_color: pbr
            .and_then(|p| p.base_color_factor)
            .unwrap_or([1.0, 1.0, 1.0, 1.0]),
        metallic: pbr.map(|p| p.metallic_factor.unwrap_or(1.0)).unwrap_or(0.0),
        roughness: pbr.map(|p| p.roughness_factor.unwrap_or(1.0)).unwrap_or(1.0),
        reflection: 1.0,
        emissive: def.emissive_factor.unwrap_or([0.0; 3]),
        double_sided: def.double_sided.unwrap_or(false),
        alpha_cutoff: if def.alpha_mode.as_deref() == Some("MASK") {
            Some(def.alpha_cutoff.unwrap_or(0.5))
        } else {
            None
        },
        base_color_texture: texture,
        // glTF packs metallic in B and roughness in G of one texture; the
        // per-channel plates are a 3D Material feature, so imported models
        // keep their scalar factors here.
        metallic_texture: None,
        roughness_texture: None,
        cutoff_texture: None,
        displacement: None,
    }
}

fn node_matrix(node: &NodeDef) -> Mat4 {
    if let Some(m) = node.matrix {
        // glTF stores matrices column-major; Mat4::from_rows takes row-major.
        return Mat4::from_rows([
            [m[0], m[4], m[8], m[12]],
            [m[1], m[5], m[9], m[13]],
            [m[2], m[6], m[10], m[14]],
            [m[3], m[7], m[11], m[15]],
        ]);
    }
    let t = node.translation.unwrap_or([0.0; 3]);
    let s = node.scale.unwrap_or([1.0; 3]);
    let q = node.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let r = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ];
    Mat4::from_rows([
        [r[0][0] * s[0], r[0][1] * s[1], r[0][2] * s[2], t[0]],
        [r[1][0] * s[0], r[1][1] * s[1], r[1][2] * s[2], t[1]],
        [r[2][0] * s[0], r[2][1] * s[1], r[2][2] * s[2], t[2]],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

fn build_primitive(gltf: &Gltf, sources: &Sources, primitive: &PrimitiveDef) -> Result<Mesh, String> {
    if primitive.mode.unwrap_or(4) != 4 {
        return Err("only triangle primitives are supported".into());
    }
    let positions = read_accessor(
        gltf,
        sources,
        *primitive.attributes.get("POSITION").ok_or("primitive has no POSITION")?,
    )?;
    let normals = match primitive.attributes.get("NORMAL") {
        Some(&i) => read_accessor(gltf, sources, i)?,
        None => Vec::new(),
    };
    let uvs = match primitive.attributes.get("TEXCOORD_0") {
        Some(&i) => read_accessor(gltf, sources, i)?,
        None => Vec::new(),
    };
    let vec3 = |rows: &[Vec<f32>], i: usize| -> Vec3 {
        rows.get(i)
            .and_then(|r| {
                if r.len() >= 3 {
                    Some(Vec3::new(r[0], r[1], r[2]))
                } else {
                    None
                }
            })
            .unwrap_or_default()
    };
    let mut mesh = Mesh::default();
    for i in 0..positions.len() {
        mesh.vertices.push(MeshVertex {
            position: vec3(&positions, i),
            normal: vec3(&normals, i),
            uv: uvs
                .get(i)
                .map(|u| [u[0], *u.get(1).unwrap_or(&0.0)])
                .unwrap_or([0.0, 0.0]),
        });
    }
    let indices: Vec<u32> = match primitive.indices {
        Some(i) => read_accessor(gltf, sources, i)?
            .into_iter()
            .map(|r| r[0].max(0.0) as u32)
            .collect(),
        None => (0..positions.len() as u32).collect(),
    };
    mesh.indices = indices;
    Ok(mesh)
}

/// Walk one node subtree, emitting a part per triangle primitive.
///
/// `parent` is the world transform of the parent node, so a part's baked
/// `world` is the matrix the node chain gives at rest. The node's own rest
/// matrix comes from `nodes`, which is built once up front and reused by the
/// animation evaluator.
fn visit(
    gltf: &Gltf,
    sources: &Sources,
    nodes: &[AnimNode],
    index: usize,
    parent: &Mat4,
    out: &mut Vec<ModelPart>,
    part_node: &mut Vec<Option<usize>>,
    depth: usize,
) {
    if depth > 256 {
        return;
    }
    let Some(node) = gltf.nodes.get(index) else { return };
    let Some(rest) = nodes.get(index) else { return };
    let world = *parent * rest.rest;
    if let Some(mesh_index) = node.mesh {
        if let Some(mesh) = gltf.meshes.get(mesh_index) {
            for primitive in &mesh.primitives {
                let Ok(geometry) = build_primitive(gltf, sources, primitive) else {
                    continue;
                };
                if geometry.is_empty() {
                    continue;
                }
                let mut geometry = geometry;
                geometry.name = node.name.clone().unwrap_or_default();
                part_node.push(Some(index));
                out.push(ModelPart {
                    mesh: geometry,
                    material: material_at(gltf, sources, primitive.material),
                    world,
                });
            }
        }
    }
    for &child in &node.children {
        visit(gltf, sources, nodes, child, &world, out, part_node, depth + 1);
    }
}

/// Build the node hierarchy the animation evaluator walks.
///
/// Every node gets an entry, not just the ones a scene lists, because a
/// channel can target a node that is only reachable as a child.
fn node_hierarchy(gltf: &Gltf) -> Vec<AnimNode> {
    let mut nodes: Vec<AnimNode> = gltf
        .nodes
        .iter()
        .map(|node| AnimNode {
            rest: node_matrix(node),
            parent: None,
            track: None,
        })
        .collect();
    for (index, node) in gltf.nodes.iter().enumerate() {
        for &child in &node.children {
            if let Some(slot) = nodes.get_mut(child) {
                slot.parent = Some(index);
            }
        }
    }
    nodes
}

/// Read one sampler's keys, expanded into the "held" form `STEP` needs.
fn sampler_keys(
    gltf: &Gltf,
    sources: &Sources,
    sampler: &SamplerDef,
) -> Option<(Vec<f32>, Vec<Vec<f32>>)> {
    let times: Vec<f32> = read_accessor(gltf, sources, sampler.input)
        .ok()?
        .iter()
        .map(|row| row.first().copied().unwrap_or(0.0))
        .collect();
    let rows = read_accessor(gltf, sources, sampler.output).ok()?;
    // `CUBICSPLINE` stores an in-tangent, a value and an out-tangent per key.
    // Tangents are dropped and the value is interpolated linearly; Blender
    // only emits cubic when a curve is explicitly set to Bezier.
    let stride = if sampler.interpolation.as_deref() == Some("CUBICSPLINE") {
        3
    } else {
        1
    };
    let values: Vec<Vec<f32>> = rows
        .into_iter()
        .enumerate()
        .filter(|(i, _)| stride == 1 || i % 3 == 1)
        .map(|(_, row)| row)
        .collect();
    let count = times.len().min(values.len());
    if count == 0 {
        return None;
    }
    let times = times[..count].to_vec();
    let values = values[..count].to_vec();
    if sampler.interpolation.as_deref() == Some("STEP") {
        return Some(step_hold(&times, values));
    }
    Some((times, values))
}

/// Turn `STEP` keys into pairs a linear sampler can evaluate.
///
/// A stepped channel holds a value until the next key and then jumps, which
/// linear interpolation cannot express. Duplicating each value a hair before
/// the following key turns the jump into a segment short enough to be
/// invisible at any frame rate.
fn step_hold(times: &[f32], values: Vec<Vec<f32>>) -> (Vec<f32>, Vec<Vec<f32>>) {
    if values.len() < 2 {
        return (times.to_vec(), values);
    }
    let mut out_times = Vec::with_capacity(values.len() * 2);
    let mut out_values = Vec::with_capacity(values.len() * 2);
    for (i, value) in values.iter().enumerate() {
        out_times.push(times[i]);
        out_values.push(value.clone());
        if let Some(&next) = times.get(i + 1) {
            let hold = next - (next - times[i]).abs().max(1.0e-4) * 1.0e-4;
            if hold > times[i] {
                out_times.push(hold);
                out_values.push(value.clone());
            }
        }
    }
    (out_times, out_values)
}

fn vec3_track(times: Vec<f32>, values: &[Vec<f32>]) -> Vec3Track {
    Vec3Track {
        times,
        values: values
            .iter()
            .map(|row| {
                [
                    row.first().copied().unwrap_or(0.0),
                    row.get(1).copied().unwrap_or(0.0),
                    row.get(2).copied().unwrap_or(0.0),
                ]
            })
            .collect(),
    }
}

/// Attach every animation channel in the file to its node.
///
/// glTF can carry several clips in one file; Noda has no clip selector, so
/// they are merged into one timeline. Returns the longest key time, or `None`
/// when no channel could be read.
fn attach_animation(gltf: &Gltf, sources: &Sources, nodes: &mut [AnimNode]) -> Option<f32> {
    let mut animated = false;
    for animation in &gltf.animations {
        for channel in &animation.channels {
            let Some(node_index) = channel.target.node else { continue };
            let Some(sampler) = animation.samplers.get(channel.sampler) else { continue };
            let Some((times, values)) = sampler_keys(gltf, sources, sampler) else { continue };
            let Some(node) = nodes.get_mut(node_index) else { continue };
            let track = node.track.get_or_insert_with(PartAnim::default);
            match channel.target.path.as_str() {
                "translation" => track.translate = Some(vec3_track(times, &values)),
                "scale" => track.scale = Some(vec3_track(times, &values)),
                "rotation" => {
                    let quats: Vec<[f32; 4]> = values
                        .iter()
                        .map(|row| {
                            [
                                row.first().copied().unwrap_or(0.0),
                                row.get(1).copied().unwrap_or(0.0),
                                row.get(2).copied().unwrap_or(0.0),
                                row.get(3).copied().unwrap_or(1.0),
                            ]
                        })
                        .collect();
                    track.rotate = Some(RotateTrack::Quat { times, values: quats });
                }
                // Morph-target weights need the morph data itself, which this
                // reader does not load; ignoring the channel leaves the node
                // animating everything else it was given.
                _ => continue,
            }
            animated = true;
        }
    }
    if !animated {
        return None;
    }
    Some(
        nodes
            .iter()
            .filter_map(|node| node.track.as_ref())
            .fold(0.0f32, |end, track| end.max(track.end())),
    )
}

fn build(gltf: Gltf, sources: Sources) -> Model {
    let mut model = Model::default();
    let mut nodes = node_hierarchy(&gltf);
    let mut part_node: Vec<Option<usize>> = Vec::new();
    let roots = gltf
        .scene
        .and_then(|i| gltf.scenes.get(i))
        .map(|s| s.nodes.clone())
        .unwrap_or_else(|| (0..gltf.nodes.len()).collect());
    for root in roots {
        visit(
            &gltf,
            &sources,
            &nodes,
            root,
            &Mat4::IDENTITY,
            &mut model.parts,
            &mut part_node,
            0,
        );
    }
    if let Some(duration) = attach_animation(&gltf, &sources, &mut nodes) {
        model.animation = Some(Animation { duration, nodes, part_node });
    }
    model
}

/// Parse a GLB byte buffer into a flattened model.
pub fn parse_glb(bytes: &[u8]) -> Result<Model, String> {
    if bytes.len() < 20 || u32_at(bytes, 0)? != GLB_MAGIC {
        return Err("not a GLB file (bad magic)".into());
    }
    if u32_at(bytes, 4)? != 2 {
        return Err("only glTF 2.0 GLB is supported".into());
    }
    let total = u32_at(bytes, 8)? as usize;
    if total > bytes.len() {
        return Err("GLB header declares more bytes than are present".into());
    }
    let mut at = 12usize;
    let mut json: Option<Gltf> = None;
    let mut bin: &[u8] = &[];
    while at + 8 <= total {
        let length = u32_at(bytes, at)? as usize;
        let ty = u32_at(bytes, at + 4)?;
        let data = bytes
            .get(at + 8..at + 8 + length)
            .ok_or_else(|| "GLB chunk is truncated".to_string())?;
        match ty {
            JSON_CHUNK => {
                json = Some(serde_json::from_slice(data).map_err(|e| format!("bad GLB JSON: {e}"))?);
            }
            BIN_CHUNK => bin = data,
            _ => {}
        }
        at += 8 + length;
    }
    let gltf = json.ok_or_else(|| "GLB has no JSON chunk".to_string())?;
    let buffers = vec![bin.to_vec()];
    Ok(build(gltf, Sources { buffers: &buffers, base_dir: None }))
}

/// Parse a text `.gltf` document.
///
/// `base_dir` is the directory the document lives in; it resolves external
/// `.bin` buffers and image files. Inline `data:` URIs work without it.
pub fn parse_gltf(text: &str, base_dir: Option<&Path>) -> Result<Model, String> {
    let gltf: Gltf = serde_json::from_str(text).map_err(|e| format!("bad glTF JSON: {e}"))?;
    // Resolve every buffer up front: a missing `.bin` is a hard error because
    // it makes every accessor unreadable, unlike a missing texture.
    let mut buffers: Vec<Vec<u8>> = Vec::with_capacity(gltf.buffers.len());
    for (i, def) in gltf.buffers.iter().enumerate() {
        match &def.uri {
            Some(uri) => {
                let mut bytes = uri_bytes(uri, base_dir).map_err(|e| format!("buffer {i}: {e}"))?;
                // The declared length is authoritative: a file that appends
                // padding past it would otherwise feed garbage to accessors
                // whose offsets are relative to the buffer's real start.
                if def.byte_length > 0 && bytes.len() > def.byte_length {
                    bytes.truncate(def.byte_length);
                }
                buffers.push(bytes);
            }
            // A buffer without a URI only exists inside a GLB; in a text file
            // it means the exporter wrote a GLB buffer list into a .gltf.
            None => {
                return Err(format!(
                    "buffer {i} has no URI and there is no GLB chunk to read it from"
                ))
            }
        }
    }
    if buffers.is_empty() && !gltf.buffer_views.is_empty() {
        return Err("glTF declares buffer views but no buffers".into());
    }
    Ok(build(gltf, Sources { buffers: &buffers, base_dir }))
}

// ---------------------------------------------------------------------------
// Loading and caching
// ---------------------------------------------------------------------------

/// Load a GLB, reusing a cached parse while the file on disk is unchanged.
pub fn load_glb(path: &Path) -> Result<Arc<Model>, String> {
    // Projects usually store a relative path. Canonicalising makes the cache
    // key the file, not the spelling, so two folders with a `model.glb` cannot
    // silently serve each other's geometry.
    let key = super::import::canonical(path);
    super::import::cached(&key, || {
        let bytes = fs::read(&key).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        parse_glb(&bytes)
    })
}

/// Load a text glTF, reusing a cached parse while the file is unchanged.
pub fn load_gltf(path: &Path) -> Result<Arc<Model>, String> {
    let key = super::import::canonical(path);
    super::import::cached(&key, || {
        let text = fs::read_to_string(&key)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let dir = key.parent().map(Path::to_path_buf);
        parse_gltf(&text, dir.as_deref())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(ty: u32, data: &[u8]) -> Vec<u8> {
        // The declared length includes the alignment padding, and the next
        // chunk starts at header + that length.
        let padded = (data.len() + 3) & !3;
        let mut out = (padded as u32).to_le_bytes().to_vec();
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(data);
        while out.len() < 8 + padded {
            // glTF pads JSON with spaces and BIN with zeroes; serde rejects
            // trailing NULs after the JSON object.
            out.push(if ty == JSON_CHUNK { b' ' } else { 0 });
        }
        out
    }

    fn triangle_bin() -> Vec<u8> {
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        for i in [0u16, 1, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        bin
    }

    fn sample_json() -> &'static str {
        r#"{
          "asset":{"version":"2.0"},
          "scene":0,
          "scenes":[{"nodes":[0]}],
          "nodes":[{"mesh":0,"translation":[1.0,2.0,3.0]}],
          "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1,"material":0}]}],
          "materials":[{"name":"brass","pbrMetallicRoughness":{
             "baseColorFactor":[0.8,0.6,0.2,1.0],"metallicFactor":0.75,"roughnessFactor":0.3}}],
          "accessors":[
            {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},
            {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}],
          "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":36},
            {"buffer":0,"byteOffset":36,"byteLength":6}]
        }"#
    }

    fn sample_glb() -> Vec<u8> {
        let bin = triangle_bin();
        let mut out = GLB_MAGIC.to_le_bytes().to_vec();
        out.extend_from_slice(&2u32.to_le_bytes());
        let mut body = chunk(JSON_CHUNK, sample_json().as_bytes());
        body.extend_from_slice(&chunk(BIN_CHUNK, &bin));
        let total = (12 + body.len()) as u32;
        // The header length must be written after the chunks are known.
        out.extend_from_slice(&total.to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn glb_yields_triangles_with_materials_and_node_transforms() {
        let model = parse_glb(&sample_glb()).expect("sample GLB should parse");
        assert_eq!(model.parts.len(), 1);
        let part = &model.parts[0];
        assert_eq!(part.mesh.triangle_count(), 1);
        assert_eq!(part.mesh.vertices[1].position.x, 1.0);
        assert_eq!(part.material.name, "brass");
        assert!((part.material.metallic - 0.75).abs() < 1e-6);
        assert!((part.material.base_color[0] - 0.8).abs() < 1e-6);
        assert_eq!(part.world.0[0][3], 1.0);
        assert_eq!(part.world.0[1][3], 2.0);
        assert_eq!(part.world.0[2][3], 3.0);
        assert!(!model.is_animated());
    }

    #[test]
    fn bad_magic_and_truncated_glb_are_rejected() {
        assert!(parse_glb(b"not a glb at all").is_err());
        assert!(parse_glb(&[0, 1, 2]).is_err());
    }

    #[test]
    fn a_text_gltf_with_an_inline_data_uri_parses() {
        let bin = triangle_bin();
        let encoded = {
            const ALPHABET: &[u8] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::new();
            for group in bin.chunks(3) {
                let b = [
                    group[0],
                    *group.get(1).unwrap_or(&0),
                    *group.get(2).unwrap_or(&0),
                ];
                let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
                out.push(ALPHABET[(n >> 18) as usize & 63] as char);
                out.push(ALPHABET[(n >> 12) as usize & 63] as char);
                out.push(if group.len() > 1 {
                    ALPHABET[(n >> 6) as usize & 63] as char
                } else {
                    '='
                });
                out.push(if group.len() > 2 {
                    ALPHABET[n as usize & 63] as char
                } else {
                    '='
                });
            }
            out
        };
        let json = sample_json().replace(
            r#""bufferViews""#,
            &format!(
                r#""buffers":[{{"uri":"data:application/octet-stream;base64,{encoded}","byteLength":{}}}],
                   "bufferViews""#,
                bin.len()
            ),
        );
        let model = parse_gltf(&json, None).expect("inline-buffer glTF should parse");
        assert_eq!(model.parts.len(), 1);
        assert_eq!(model.parts[0].mesh.triangle_count(), 1);
        assert_eq!(model.parts[0].world.0[2][3], 3.0);
    }

    #[test]
    fn a_text_gltf_without_buffers_is_rejected_clearly() {
        let json = r#"{"asset":{"version":"2.0"},"bufferViews":[{"byteLength":4}]}"#;
        let err = parse_gltf(json, None).unwrap_err();
        assert!(err.contains("no buffers"), "{err}");
        // A .gltf that references a sibling .bin must say so, not panic.
        let json = r#"{"asset":{"version":"2.0"},"buffers":[{"uri":"mesh.bin","byteLength":4}]}"#;
        let err = parse_gltf(json, Some(Path::new("C:/definitely/not/here"))).unwrap_err();
        assert!(err.contains("buffer 0"), "{err}");
    }

    #[test]
    fn base64_and_percent_decoding_handle_the_usual_cases() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("").unwrap(), Vec::<u8>::new());
        assert_eq!(percent_decode("my%20model%2B.bin"), "my model+.bin");
        assert_eq!(percent_decode("plain.bin"), "plain.bin");
    }

    /// A triangle plus a two-key animation on its single node.
    ///
    /// `channels` is the `animations[0].channels` array; `rest_translation` is
    /// what the node is authored at, so a test can prove that a channel
    /// replaces it rather than adding to it.
    fn animated_glb(channels: &str, rest_translation: [f32; 3]) -> Vec<u8> {
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        for i in [0u16, 1, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let times_at = bin.len();
        for t in [0.0f32, 1.0] {
            bin.extend_from_slice(&t.to_le_bytes());
        }
        let translate_at = bin.len();
        for v in [[0.0f32, 0.0, 0.0], [2.0, 0.0, 0.0]] {
            for c in v {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let rotate_at = bin.len();
        // Identity, then a half turn about +Y.
        for q in [[0.0f32, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 0.0]] {
            for c in q {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let json = format!(
            r#"{{
              "asset":{{"version":"2.0"}},
              "scene":0,
              "scenes":[{{"nodes":[0]}}],
              "nodes":[{{"mesh":0,"translation":[{}, {}, {}]}}],
              "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],
              "accessors":[
                {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
                {{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}},
                {{"bufferView":2,"componentType":5126,"count":2,"type":"SCALAR"}},
                {{"bufferView":3,"componentType":5126,"count":2,"type":"VEC3"}},
                {{"bufferView":4,"componentType":5126,"count":2,"type":"VEC4"}}],
              "bufferViews":[
                {{"buffer":0,"byteOffset":0,"byteLength":36}},
                {{"buffer":0,"byteOffset":36,"byteLength":6}},
                {{"buffer":0,"byteOffset":{times_at},"byteLength":8}},
                {{"buffer":0,"byteOffset":{translate_at},"byteLength":24}},
                {{"buffer":0,"byteOffset":{rotate_at},"byteLength":32}}],
              "animations":[{{"channels":{channels},"samplers":[
                {{"input":2,"output":3,"interpolation":"LINEAR"}},
                {{"input":2,"output":4,"interpolation":"LINEAR"}}]}}]
            }}"#,
            rest_translation[0], rest_translation[1], rest_translation[2]
        );
        let mut out = GLB_MAGIC.to_le_bytes().to_vec();
        out.extend_from_slice(&2u32.to_le_bytes());
        let mut body = chunk(JSON_CHUNK, json.as_bytes());
        body.extend_from_slice(&chunk(BIN_CHUNK, &bin));
        let total = (12 + body.len()) as u32;
        out.extend_from_slice(&total.to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn a_glb_animation_translates_and_rotates_its_node() {
        let channels = r#"[{"sampler":0,"target":{"node":0,"path":"translation"}},
                           {"sampler":1,"target":{"node":0,"path":"rotation"}}]"#;
        let model = parse_glb(&animated_glb(channels, [0.0, 0.0, 0.0])).expect("animated GLB");
        assert!(model.is_animated());
        assert!((model.duration() - 1.0).abs() < 1.0e-6, "{}", model.duration());
        // Halfway along: the node has slid one metre and turned 90° about Y,
        // which sends +X to -Z.
        let mid = model.part_world(0, 0.5);
        assert!((mid.0[0][3] - 1.0).abs() < 1.0e-5, "{:?}", mid.0);
        let axis = mid.transform_vector(Vec3::X);
        assert!(axis.x.abs() < 1.0e-5, "{axis:?}");
        assert!((axis.z + 1.0).abs() < 1.0e-5, "{axis:?}");
        // Past the last key the final pose is held.
        let end = model.part_world(0, 5.0);
        assert!((end.0[0][3] - 2.0).abs() < 1.0e-5, "{:?}", end.0);
    }

    #[test]
    fn a_rotation_only_channel_keeps_the_authored_translation() {
        // SuzanneAnim.glb is exactly this shape: the node sits at a fixed
        // offset and the action only spins it.
        let channels = r#"[{"sampler":1,"target":{"node":0,"path":"rotation"}}]"#;
        let model = parse_glb(&animated_glb(channels, [0.0, 0.7, -4.0])).expect("animated GLB");
        let at_rest = model.part_world(0, 0.0);
        assert!((at_rest.0[1][3] - 0.7).abs() < 1.0e-5, "{:?}", at_rest.0);
        assert!((at_rest.0[2][3] + 4.0).abs() < 1.0e-5, "{:?}", at_rest.0);
        // The baked rest world is the same matrix, so a static render agrees
        // with frame zero.
        assert!((model.parts[0].world.0[1][3] - 0.7).abs() < 1.0e-5);
    }

    #[test]
    fn a_stepped_channel_holds_until_the_next_key() {
        let (times, values) = step_hold(
            &[0.0, 1.0],
            vec![vec![0.0, 0.0, 0.0], vec![9.0, 0.0, 0.0]],
        );
        let track = vec3_track(times, &values);
        assert_eq!(track.sample(0.5), [0.0, 0.0, 0.0]);
        assert_eq!(track.sample(0.99), [0.0, 0.0, 0.0]);
        assert_eq!(track.sample(1.0), [9.0, 0.0, 0.0]);
    }

    #[test]
    fn a_glb_without_animation_stays_static() {
        let model = parse_glb(&sample_glb()).expect("static GLB");
        assert!(!model.is_animated());
        assert!(model.animation.is_none());
    }
}
