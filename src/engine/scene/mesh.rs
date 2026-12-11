//! Minimal geometry containers shared by icon meshes and imported models.
//!
//! The 3D viewport draws through `egui::Painter`, so geometry has to be small
//! and easy to project rather than GPU-ready. A [`Mesh`] keeps the common
//! glTF-style attributes — position, normal, UV — plus an index buffer, and
//! both the OBJ icon loader and the GLB loader produce the same shape.
//!
//! OBJ corners are stored as `v/vt/vn` with one-based indices. A vertex is
//! emitted for each distinct `(v, vt, vn)` triple, because a position shared
//! between two faces with different normals has to stay two vertices once we
//! shade it. Polygons are triangulated as a fan, which is what Blender's
//! exporters already assume for these mostly-triangular icons.

use std::collections::HashMap;

use super::math::{Mat4, Vec3};

/// One indexed corner of a triangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeshVertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub uv: [f32; 2],
}

/// A triangulated mesh with per-corner attributes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub name: String,
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Axis-aligned bounds of the positions, or `None` for an empty mesh.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let first = self.vertices.first()?.position;
        let mut min = first;
        let mut max = first;
        for v in &self.vertices {
            min = min.min(v.position);
            max = max.max(v.position);
        }
        Some((min, max))
    }

    /// Apply a transform to every corner. Normals use the inverse-transpose
    /// direction transform, so non-uniform scales keep them perpendicular.
    pub fn transformed(&self, m: &Mat4) -> Mesh {
        let normal_m = match m.try_inverse() {
            Some(inv) => inv.transpose(),
            None => Mat4::IDENTITY,
        };
        let mut out = self.clone();
        for v in &mut out.vertices {
            v.position = m.transform_point(v.position);
            let n = normal_m.transform_vector(v.normal);
            v.normal = if n.length() > 1.0e-8 {
                n.normalized()
            } else {
                v.normal
            };
        }
        out
    }

    /// Replace every normal with the area-weighted average of the faces that
    /// touch its position.
    ///
    /// Importers call this when a file carries geometry but no normals, which
    /// Alembic commonly does. Corners that share a position get the same
    /// normal, so the result is smooth; a file that wants hard edges has to
    /// split its vertices, and most exporters already do.
    pub fn recompute_normals(&mut self) {
        if self.vertices.is_empty() || self.indices.len() < 3 {
            return;
        }
        let mut sums = vec![Vec3::ZERO; self.vertices.len()];
        for tri in self.indices.chunks_exact(3) {
            let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            let (Some(va), Some(vb), Some(vc)) = (
                self.vertices.get(a),
                self.vertices.get(b),
                self.vertices.get(c),
            ) else {
                continue;
            };
            // The cross product's length is twice the triangle area, which
            // weights big faces more than slivers without a separate pass.
            let face = (vb.position - va.position).cross(vc.position - va.position);
            for index in [a, b, c] {
                sums[index] = sums[index] + face;
            }
        }
        for (vertex, sum) in self.vertices.iter_mut().zip(sums) {
            vertex.normal = if sum.length() > 1.0e-12 {
                sum.normalized()
            } else {
                Vec3::Z
            };
        }
    }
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

/// Parse the subset of Wavefront OBJ used by the supplied icon meshes and by
/// typical exporters: `v`, `vt`, `vn` and `f` with any mix of `v/vt/vn`,
/// `v//vn`, `v/vt` or bare `v` corners. Unsupported records are ignored.
/// Malformed faces are skipped rather than aborting the whole mesh.
pub fn parse_obj(text: &str) -> Mesh {
    let mut positions: Vec<Vec3> = Vec::new();
    let mut normals: Vec<Vec3> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();

    let mut mesh = Mesh::default();
    // (position, uv, normal) -> emitted vertex; the face id is included when
    // the source has no normal so two neighbouring faces do not share a
    // computed one.
    let mut corners: HashMap<(usize, usize, usize, usize), u32> = HashMap::new();

    for (face_id, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let tag = match parts.next() {
            Some(tag) => tag,
            None => continue,
        };
        match tag {
            "v" => {
                let nums: Vec<f32> = parts.filter_map(|p| p.parse().ok()).collect();
                if nums.len() >= 3 {
                    positions.push(Vec3::new(nums[0], nums[1], nums[2]));
                }
            }
            "vt" => {
                let nums: Vec<f32> = parts.filter_map(|p| p.parse().ok()).collect();
                if !nums.is_empty() {
                    uvs.push([nums[0], *nums.get(1).unwrap_or(&0.0)]);
                }
            }
            "vn" => {
                let nums: Vec<f32> = parts.filter_map(|p| p.parse().ok()).collect();
                if nums.len() >= 3 {
                    normals.push(Vec3::new(nums[0], nums[1], nums[2]));
                }
            }
            "f" => {
                let mut resolved: Vec<(usize, usize, usize)> = Vec::new();
                let mut ok = true;
                for token in parts {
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
                // Fallback normal for faces whose file has none.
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
                    let key = (p, t, n, if n == usize::MAX { face_id } else { 0 });
                    let index = if let Some(&i) = corners.get(&key) {
                        i
                    } else {
                        let i = mesh.vertices.len() as u32;
                        mesh.vertices.push(MeshVertex {
                            position: positions[p],
                            normal: normals.get(n).copied().unwrap_or(face_normal),
                            uv: uvs.get(t).copied().unwrap_or([0.0, 0.0]),
                        });
                        corners.insert(key, i);
                        i
                    };
                    emitted.push(index);
                }
                for i in 1..emitted.len() - 1 {
                    mesh.indices.push(emitted[0]);
                    mesh.indices.push(emitted[i]);
                    mesh.indices.push(emitted[i + 1]);
                }
            }
            _ => {}
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obj_faces_become_triangles_with_deduplicated_corners() {
        let obj = "\
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
vt 0 0
vt 1 0
vt 1 1
vt 0 1
vn 0 0 1
f 1/1/1 2/2/1 3/3/1 4/4/1
";
        let mesh = parse_obj(obj);
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(mesh.triangle_count(), 2);
        assert_eq!(mesh.indices, vec![0, 1, 2, 0, 2, 3]);
        assert_eq!(mesh.vertices[2].uv, [1.0, 1.0]);
        assert_eq!(mesh.vertices[0].normal, Vec3::Z);
    }

    #[test]
    fn obj_negative_indices_and_missing_attributes_are_accepted() {
        let obj = "\
v 0 0 0
v 1 0 0
v 0 1 0
f -3 -2 -1
f 1//1 2//1 3//1
";
        let mesh = parse_obj(obj);
        assert_eq!(mesh.triangle_count(), 2);
        assert_eq!(mesh.vertices[0].position, Vec3::new(0.0, 0.0, 0.0));
        // The bare face gets a computed +Z normal; the //vn face gets the
        // declared one, so the two faces must not share corners.
        assert_eq!(mesh.vertices.len(), 6);
    }

    #[test]
    fn malformed_faces_do_not_abort_the_mesh() {
        let obj = "\
v 0 0 0
v 1 0 0
v 0 1 0
f 1 2 99
f 1 2 3
";
        let mesh = parse_obj(obj);
        assert_eq!(mesh.triangle_count(), 1);
    }

    #[test]
    fn transformed_mesh_moves_positions_and_renormalises_normals() {
        let obj = "\
v 0 0 0
v 1 0 0
v 0 1 0
vn 0 0 1
f 1//1 2//1 3//1
";
        let mesh = parse_obj(obj);
        let moved = mesh.transformed(&Mat4::translation(Vec3::new(10.0, 0.0, 0.0)));
        assert_eq!(moved.vertices[0].position, Vec3::new(10.0, 0.0, 0.0));
        assert_eq!(moved.vertices[0].normal, Vec3::Z);
        let (min, max) = moved.bounds().unwrap();
        assert_eq!(min, Vec3::new(10.0, 0.0, 0.0));
        assert_eq!(max, Vec3::new(11.0, 1.0, 0.0));
    }
}
