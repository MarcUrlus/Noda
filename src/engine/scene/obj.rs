//! Wavefront OBJ + MTL import for 3D Model.
//!
//! [`super::mesh::parse_obj`] already reads the geometry used by the node
//! icons, but it produces one anonymous mesh and knows nothing about
//! materials. A 3D Model needs more: separate drawable parts per object and
//! per material, so a model can keep the colours its author assigned, and a
//! `.mtl` library read from next to the `.obj`.
//!
//! OBJ has no animation, no hierarchy worth the name and no units, so the
//! result is a static [`Model`] whose parts all sit at the identity. Y-up is
//! assumed, which is what every OBJ exporter writes.

use std::collections::HashMap;
use std::path::Path;

use super::math::{Mat4, Vec3};
use super::material::PbrMaterial;
use super::mesh::{Mesh, MeshVertex};
use super::model::{Model, ModelPart};
use crate::engine::Image;

/// Materials read from a `.mtl` file, keyed by their `newmtl` name.
#[derive(Clone, Debug, Default)]
pub struct MtlLibrary {
    pub materials: HashMap<String, PbrMaterial>,
}

impl MtlLibrary {
    fn get(&self, name: &str) -> PbrMaterial {
        self.materials
            .get(name)
            .cloned()
            .unwrap_or_else(|| PbrMaterial {
                name: name.to_string(),
                ..Default::default()
            })
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn load_texture(path: &str, base_dir: Option<&Path>) -> Option<std::sync::Arc<Image>> {
    let path = Path::new(path);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir?.join(path)
    };
    let bytes = std::fs::read(&resolved).ok()?;
    let decoded = image::load_from_memory(&bytes).ok()?.to_rgba8();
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
    Some(std::sync::Arc::new(Image {
        w,
        h,
        px,
        channels: Default::default(),
        alpha_state: crate::engine::AlphaState::Premultiplied,
        windows: None,
        deep: None,
    }))
}

/// A texture path from an MTL map line, with its option flags removed.
///
/// Map statements look like `map_Kd -s 1 1 1 -o 0 0 0 brick.png`; the options
/// take a known number of numeric arguments, so walking them off is enough.
fn map_path(rest: &str) -> Option<String> {
    let mut tokens = rest.split_whitespace().peekable();
    while let Some(token) = tokens.peek().copied() {
        if !token.starts_with('-') {
            break;
        }
        tokens.next();
        let arity = match token {
            "-o" | "-s" | "-t" => 3,
            "-mm" => 2,
            "-bm" | "-boost" | "-texres" | "-clamp" | "-blendu" | "-blendv" | "-imfchan" => 1,
            _ => 0,
        };
        for _ in 0..arity {
            tokens.next();
        }
    }
    let tail: Vec<&str> = tokens.collect();
    if tail.is_empty() {
        None
    } else {
        Some(tail.join(" "))
    }
}

/// Parse a `.mtl` library.
///
/// `base_dir` is the directory the `.mtl` lives in; it resolves `map_Kd` and
/// friends. A missing texture is skipped rather than failing the import, so a
/// model whose images were not shipped still draws with its flat colours.
pub fn parse_mtl(text: &str, base_dir: Option<&Path>) -> MtlLibrary {
    let mut library = MtlLibrary::default();
    let mut current: Option<PbrMaterial> = None;
    let mut name = String::new();

    let flush = |current: &mut Option<PbrMaterial>, name: &str, library: &mut MtlLibrary| {
        if let Some(material) = current.take() {
            library.materials.insert(name.to_string(), material);
        }
    };

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (tag, rest) = match line.split_once(char::is_whitespace) {
            Some((tag, rest)) => (tag, rest.trim()),
            None => (line, ""),
        };
        match tag {
            "newmtl" => {
                flush(&mut current, &name, &mut library);
                name = rest.to_string();
                current = Some(PbrMaterial {
                    name: name.clone(),
                    double_sided: true,
                    ..Default::default()
                });
            }
            _ => {}
        }
        let Some(material) = current.as_mut() else {
            continue;
        };
        match tag {
            "Kd" => {
                let v: Vec<f32> = rest.split_whitespace().filter_map(|t| t.parse().ok()).collect();
                if v.len() >= 3 {
                    material.base_color[0] = v[0];
                    material.base_color[1] = v[1];
                    material.base_color[2] = v[2];
                }
            }
            "Ke" => {
                let v: Vec<f32> = rest.split_whitespace().filter_map(|t| t.parse().ok()).collect();
                if v.len() >= 3 {
                    material.emissive = [v[0], v[1], v[2]];
                }
            }
            // `Ns` is a Phong specular exponent, not a roughness. The usual
            // remap keeps 0 glossy and 1000 rough without a lookup table.
            "Ns" => {
                if let Ok(ns) = rest.split_whitespace().next().unwrap_or("").parse::<f32>() {
                    let ns = ns.clamp(0.0, 1000.0);
                    material.roughness = 1.0 - (ns / 1000.0).sqrt();
                }
            }
            "d" => {
                if let Ok(d) = rest.split_whitespace().next().unwrap_or("").parse::<f32>() {
                    material.base_color[3] = d.clamp(0.0, 1.0);
                }
            }
            // `Tr` is the inverse of `d`; some exporters write one, some the
            // other, and both appearing means the later line wins.
            "Tr" => {
                if let Ok(tr) = rest.split_whitespace().next().unwrap_or("").parse::<f32>() {
                    material.base_color[3] = 1.0 - tr.clamp(0.0, 1.0);
                }
            }
            "map_Kd" => {
                if let Some(path) = map_path(rest) {
                    material.base_color_texture = load_texture(&path, base_dir);
                }
            }
            _ => {}
        }
    }
    flush(&mut current, &name, &mut library);
    library
}

/// Resolve an OBJ index: positive values are one-based, negative values count
/// backwards from the end of the attribute array.
fn obj_index(raw: &str, len: usize) -> Option<usize> {
    if raw.is_empty() || len == 0 {
        return None;
    }
    let n: isize = raw.parse().ok()?;
    let idx = if n > 0 { n - 1 } else { len as isize + n };
    if idx >= 0 && (idx as usize) < len {
        Some(idx as usize)
    } else {
        None
    }
}

/// One `o`/`g`/`usemtl` run of faces, turned into a mesh at the end.
#[derive(Default)]
struct Group {
    material: String,
    mesh: Mesh,
    corners: HashMap<(usize, usize, usize, usize), u32>,
}

/// Parse an OBJ document into a model.
///
/// Faces are split into parts at every `o`, `g` and `usemtl` boundary, which
/// is how exporters mark separate drawable objects. Geometry is Y-up and in
/// the file's own units, matching glTF's metre convention closely enough that
/// a model does not change size when its format changes.
pub fn parse_obj_model(text: &str, library: &MtlLibrary) -> Model {
    let mut positions: Vec<Vec3> = Vec::new();
    let mut normals: Vec<Vec3> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();

    let mut groups: Vec<Group> = Vec::new();
    let mut current_material = String::new();
    let mut current_name = String::new();
    let mut face_id = 0usize;

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (tag, rest) = match line.split_once(char::is_whitespace) {
            Some((tag, rest)) => (tag, rest.trim()),
            None => (line, ""),
        };
        match tag {
            "v" => {
                let nums: Vec<f32> = rest.split_whitespace().filter_map(|p| p.parse().ok()).collect();
                if nums.len() >= 3 {
                    positions.push(Vec3::new(nums[0], nums[1], nums[2]));
                }
            }
            "vt" => {
                let nums: Vec<f32> = rest.split_whitespace().filter_map(|p| p.parse().ok()).collect();
                if !nums.is_empty() {
                    uvs.push([nums[0], *nums.get(1).unwrap_or(&0.0)]);
                }
            }
            "vn" => {
                let nums: Vec<f32> = rest.split_whitespace().filter_map(|p| p.parse().ok()).collect();
                if nums.len() >= 3 {
                    normals.push(Vec3::new(nums[0], nums[1], nums[2]));
                }
            }
            "o" | "g" => {
                current_name = rest.to_string();
                // A new object with no faces yet is not a part on its own.
                if groups.last().map_or(false, |g| !g.mesh.indices.is_empty()) {
                    groups.push(Group::default());
                }
            }
            "usemtl" => {
                current_material = rest.to_string();
                if groups.last().map_or(false, |g| !g.mesh.indices.is_empty()) {
                    groups.push(Group::default());
                }
            }
            "f" => {
                if groups.is_empty() {
                    groups.push(Group::default());
                }
                let group = groups.last_mut().unwrap();
                if group.mesh.name.is_empty() {
                    group.mesh.name = current_name.clone();
                }
                if group.material.is_empty() {
                    group.material = current_material.clone();
                }

                let mut resolved: Vec<(usize, usize, usize)> = Vec::new();
                let mut ok = true;
                for token in rest.split_whitespace() {
                    let mut fields = token.split('/');
                    let p = match obj_index(fields.next().unwrap_or(""), positions.len()) {
                        Some(i) => i,
                        None => {
                            ok = false;
                            break;
                        }
                    };
                    let t = fields
                        .next()
                        .and_then(|s| obj_index(s, uvs.len()))
                        .unwrap_or(usize::MAX);
                    let n = fields
                        .next()
                        .and_then(|s| obj_index(s, normals.len()))
                        .unwrap_or(usize::MAX);
                    resolved.push((p, t, n));
                }
                if !ok || resolved.len() < 3 {
                    continue;
                }
                face_id += 1;
                let face_normal = {
                    let a = positions[resolved[0].0];
                    let b = positions[resolved[1].0];
                    let c = positions[resolved[2].0];
                    let n = (b - a).cross(c - a);
                    if n.length() > 1.0e-8 {
                        n.normalized()
                    } else {
                        Vec3::Z
                    }
                };
                let mut emitted = Vec::with_capacity(resolved.len());
                for &(p, t, n) in &resolved {
                    // Faces without normals must not share corners, or the
                    // computed normal would smear across a crease.
                    let key = (p, t, n, if n == usize::MAX { face_id } else { 0 });
                    let index = if let Some(&i) = group.corners.get(&key) {
                        i
                    } else {
                        let i = group.mesh.vertices.len() as u32;
                        group.mesh.vertices.push(MeshVertex {
                            position: positions[p],
                            normal: normals.get(n).copied().unwrap_or(face_normal),
                            uv: uvs.get(t).copied().unwrap_or([0.0, 0.0]),
                        });
                        group.corners.insert(key, i);
                        i
                    };
                    emitted.push(index);
                }
                for i in 1..emitted.len() - 1 {
                    group.mesh.indices.push(emitted[0]);
                    group.mesh.indices.push(emitted[i]);
                    group.mesh.indices.push(emitted[i + 1]);
                }
            }
            _ => {}
        }
    }

    let mut model = Model::default();
    for group in groups {
        if group.mesh.is_empty() {
            continue;
        }
        let material = library.get(&group.material);
        model.parts.push(ModelPart {
            mesh: group.mesh,
            material,
            world: Mat4::IDENTITY,
        });
    }
    model
}

/// Read an OBJ from disk, together with its `mtllib` libraries.
pub fn load_obj(path: &Path) -> Result<Model, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let base_dir = path.parent().map(Path::to_path_buf);
    let mut library = MtlLibrary::default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("mtllib ") {
            for name in rest.split_whitespace() {
                let mtl_path = match &base_dir {
                    Some(dir) => dir.join(name),
                    None => Path::new(name).to_path_buf(),
                };
                // A missing .mtl is not fatal: the model still has geometry
                // and falls back to the default material.
                if let Ok(mtl) = std::fs::read_to_string(&mtl_path) {
                    let parsed = parse_mtl(&mtl, mtl_path.parent());
                    library.materials.extend(parsed.materials);
                }
            }
        }
    }
    let model = parse_obj_model(&text, &library);
    if model.is_empty() {
        return Err(format!("{} contains no faces", path.display()));
    }
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUBE: &str = "\
mtllib box.mtl
o Box
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
vt 0 0
vt 1 0
vt 1 1
vt 0 1
usemtl red
f 1/1 2/2 3/3 4/4
o Lid
usemtl blue
f 1/1 2/2 3/3
";

    const MTL: &str = "\
newmtl red
Kd 0.8 0.1 0.1
Ns 250
d 0.5
newmtl blue
Kd 0.1 0.1 0.8
map_Kd -s 1 1 1 textures/blue.png
";

    #[test]
    fn obj_faces_split_into_parts_per_object_and_material() {
        let library = parse_mtl(MTL, None);
        let model = parse_obj_model(CUBE, &library);
        assert_eq!(model.parts.len(), 2);
        // The quad is a fan of two triangles, the lid a single triangle.
        assert_eq!(model.parts[0].mesh.triangle_count(), 2);
        assert_eq!(model.parts[0].mesh.name, "Box");
        assert_eq!(model.parts[0].material.name, "red");
        assert_eq!(model.parts[1].mesh.triangle_count(), 1);
        assert_eq!(model.parts[1].mesh.name, "Lid");
        assert_eq!(model.parts[1].material.name, "blue");
        // OBJ is static: every part sits at the identity.
        assert_eq!(model.parts[0].world, Mat4::IDENTITY);
        assert!(!model.is_animated());
    }

    #[test]
    fn mtl_colours_alpha_and_roughness_reach_the_material() {
        let library = parse_mtl(MTL, None);
        let red = library.get("red");
        assert!((red.base_color[0] - 0.8).abs() < 1e-6);
        assert!((red.base_color[3] - 0.5).abs() < 1e-6);
        // Ns 250 -> roughness 1 - sqrt(0.25) = 0.5.
        assert!((red.roughness - 0.5).abs() < 1e-6);
        // No metallic channel exists in MTL, so it stays dielectric.
        assert_eq!(red.metallic, 0.0);
        // The texture path is unresolved here, so it stays empty rather than
        // failing the parse.
        assert!(library.get("blue").base_color_texture.is_none());
    }

    #[test]
    fn mtl_tr_is_the_inverse_of_d_and_map_options_are_stripped() {
        let library = parse_mtl("newmtl x\nTr 0.25\nmap_Kd -o 1 2 3 -s 2 2 2 albedo.tif\n", None);
        let material = library.get("x");
        assert!((material.base_color[3] - 0.75).abs() < 1e-6);
        assert_eq!(map_path("-o 1 2 3 -s 2 2 2 albedo.tif").as_deref(), Some("albedo.tif"));
        assert_eq!(map_path("plain.png").as_deref(), Some("plain.png"));
    }

    #[test]
    fn a_face_without_a_material_still_draws() {
        let model = parse_obj_model("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n", &MtlLibrary::default());
        assert_eq!(model.parts.len(), 1);
        assert_eq!(model.parts[0].mesh.triangle_count(), 1);
        assert_eq!(model.parts[0].material.name, "");
    }

    #[test]
    fn negative_indices_resolve_and_malformed_faces_are_skipped() {
        let model = parse_obj_model(
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf -3 -2 -1\nf 1 2 99\n",
            &MtlLibrary::default(),
        );
        assert_eq!(model.parts.len(), 1);
        assert_eq!(model.parts[0].mesh.triangle_count(), 1);
        assert_eq!(model.parts[0].mesh.vertices[0].position, Vec3::ZERO);
    }

    #[test]
    fn a_missing_obj_is_a_clear_error() {
        let err = load_obj(Path::new("C:/definitely/not/here/model.obj")).unwrap_err();
        assert!(err.contains("cannot read"), "{err}");
    }

    /// The icon meshes shipped with the project are real Blender exports, so
    /// they exercise the loader against `mtllib`, `o` and `usemtl` for real
    /// rather than against a hand-written fixture.
    #[test]
    fn a_supplied_blender_obj_loads_with_its_mtl_material() {
        let model = load_obj(Path::new("3DIcons/Camera.obj")).expect("supplied OBJ should load");
        assert!(!model.is_empty());
        assert!(
            model.parts.iter().any(|p| p.material.name == "Material"),
            "the mtllib material should be applied: {:?}",
            model.parts.iter().map(|p| &p.material.name).collect::<Vec<_>>()
        );
        let kd = model
            .parts
            .iter()
            .find(|p| p.material.name == "Material")
            .map(|p| p.material.base_color[0])
            .unwrap();
        assert!((kd - 0.8).abs() < 1e-4, "Kd 0.8 should reach the material");
        // Ns 250 on a Blender export maps to roughness 0.5.
        let roughness = model
            .parts
            .iter()
            .find(|p| p.material.name == "Material")
            .map(|p| p.material.roughness)
            .unwrap();
        assert!((roughness - 0.5).abs() < 1e-4, "{roughness}");
        assert!(model.parts.iter().map(|p| p.mesh.triangle_count()).sum::<usize>() > 0);
    }
}
