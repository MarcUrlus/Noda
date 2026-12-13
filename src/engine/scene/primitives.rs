//! Procedural meshes for the `Model3D` node.
//!
//! A compositor scene needs geometry to project onto and to light, but asking
//! an artist to find an OBJ on disk before they can try a shadow is a needless
//! hurdle. These three shapes are the small set that covers almost every look
//! test: a ground plane, a hard-edged cube and a smooth sphere. They are built
//! as ordinary [`Mesh`] values, so everything downstream — image materials,
//! displacement, camera projection, shadow occluders and both render backends
//! — works without a special case.
//!
//! Every generator emits `TEXCOORD_0` covering 0..1 and outward-facing
//! normals. The plane's subdivisions make displacement and projected plates
//! usable on a surface that would otherwise only have four corners.

use super::math::{Mat4, Vec3};
use super::mesh::{Mesh, MeshVertex};

/// Menu options, in index order. Index 0 keeps an existing file-based node
/// unchanged when the parameter is added by migration.
pub const PRIMITIVE_OPTIONS: &[&str] = &["File", "Plane", "Cube", "Sphere"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Primitive {
    #[default]
    File,
    Plane,
    Cube,
    Sphere,
}

impl Primitive {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Plane,
            2 => Self::Cube,
            3 => Self::Sphere,
            _ => Self::File,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::File => 0,
            Self::Plane => 1,
            Self::Cube => 2,
            Self::Sphere => 3,
        }
    }

    pub fn is_file(self) -> bool {
        self == Self::File
    }
}

/// Build a mesh centred on the origin, with its longest dimension `size`.
///
/// `detail` means subdivisions per side for the plane and segments around the
/// equator for the sphere; the cube ignores it. An empty mesh is returned for
/// `Primitive::File`, which lets the compiler take one unconditional path.
pub fn generate(kind: Primitive, size: f32, detail: u32) -> Mesh {
    let size = if size.is_finite() { size.abs().max(1.0e-4) } else { 1.0 };
    match kind {
        Primitive::File => Mesh::default(),
        Primitive::Plane => plane(size, detail.clamp(1, 128)),
        Primitive::Cube => cube(size),
        Primitive::Sphere => sphere(size, detail.clamp(3, 128)),
    }
}

fn plane(size: f32, subdivisions: u32) -> Mesh {
    let n = subdivisions as usize;
    let mut mesh = Mesh {
        name: "Plane".into(),
        ..Mesh::default()
    };
    for j in 0..=n {
        let v = j as f32 / n as f32;
        for i in 0..=n {
            let u = i as f32 / n as f32;
            mesh.vertices.push(MeshVertex {
                position: Vec3::new((u - 0.5) * size, 0.0, (v - 0.5) * size),
                normal: Vec3::Y,
                uv: [u, v],
            });
        }
    }
    let stride = n + 1;
    for j in 0..n {
        for i in 0..n {
            // X cross Z points down, so the diagonal runs a-d-c-b to keep the
            // face toward +Y and match the stored normal.
            let a = (j * stride + i) as u32;
            let b = (j * stride + i + 1) as u32;
            let d = ((j + 1) * stride + i) as u32;
            let c = ((j + 1) * stride + i + 1) as u32;
            mesh.indices.extend_from_slice(&[a, d, c, a, c, b]);
        }
    }
    mesh
}

fn cube(size: f32) -> Mesh {
    let h = size * 0.5;
    let mut mesh = Mesh {
        name: "Cube".into(),
        ..Mesh::default()
    };
    // (centre normal, tangent u, bitangent v) with u cross v = the normal.
    let faces: [(Vec3, Vec3, Vec3); 6] = [
        (Vec3::X, Vec3::Y, Vec3::Z),
        (-Vec3::X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::Z, Vec3::X),
        (-Vec3::Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (-Vec3::Z, Vec3::Y, Vec3::X),
    ];
    let corners = [
        (-1.0f32, -1.0f32, 0.0f32, 0.0f32),
        (1.0, -1.0, 1.0, 0.0),
        (1.0, 1.0, 1.0, 1.0),
        (-1.0, 1.0, 0.0, 1.0),
    ];
    for (normal, u, v) in faces {
        let centre = normal * h;
        let base = mesh.vertices.len() as u32;
        for (su, sv, tu, tv) in corners {
            mesh.vertices.push(MeshVertex {
                position: centre + u * (su * h) + v * (sv * h),
                normal,
                uv: [tu, tv],
            });
        }
        mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    mesh
}

fn sphere(size: f32, segments: u32) -> Mesh {
    let radius = size * 0.5;
    let rings = (segments / 2).clamp(3, 64);
    let mut mesh = Mesh {
        name: "Sphere".into(),
        ..Mesh::default()
    };
    for j in 0..=rings {
        let phi = std::f32::consts::PI * j as f32 / rings as f32;
        let (sin_phi, cos_phi) = phi.sin_cos();
        for i in 0..=segments {
            let theta = 2.0 * std::f32::consts::PI * i as f32 / segments as f32;
            let (sin_theta, cos_theta) = theta.sin_cos();
            let direction = Vec3::new(sin_phi * cos_theta, cos_phi, sin_phi * sin_theta);
            mesh.vertices.push(MeshVertex {
                position: direction * radius,
                normal: direction,
                uv: [i as f32 / segments as f32, 1.0 - j as f32 / rings as f32],
            });
        }
    }
    let stride = segments + 1;
    for j in 0..rings {
        for i in 0..segments {
            let a = (j * stride + i) as u32;
            let b = a + 1;
            let d = ((j + 1) * stride + i) as u32;
            let c = d + 1;
            mesh.indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }
    mesh
}

/// Build a one-part `Model` for a primitive, reusing the same shape both
/// backends already accept for imported files.
pub fn model(kind: Primitive, size: f32, detail: u32, name: &str) -> Option<super::model::Model> {
    if kind.is_file() {
        return None;
    }
    let mut mesh = generate(kind, size, detail);
    mesh.name = name.to_string();
    Some(super::model::Model {
        name: name.to_string(),
        parts: vec![super::model::ModelPart {
            mesh,
            material: Default::default(),
            world: Mat4::IDENTITY,
        }],
        animation: None,
    })
}

/// A concave test fixture: a floor, left wall and roof inside one mesh.
/// A point on the floor faces an overhead light directly, yet its own roof
/// blocks the ray — the smallest useful self-shadow scenario.
#[cfg(test)]
pub fn shelter() -> Mesh {
    let unit = generate(Primitive::Cube, 2.0, 1);
    let mut out = Mesh::default();
    for (centre, scale) in [
        (Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 0.1, 1.0)),
        (Vec3::new(-0.8, 0.45, 0.0), Vec3::new(0.2, 0.45, 1.0)),
        (Vec3::new(0.0, 0.9, 0.0), Vec3::new(1.0, 0.1, 1.0)),
    ] {
        let part = unit.transformed(&Mat4::from_trs(centre, Vec3::ZERO, scale));
        let offset = out.vertices.len() as u32;
        out.vertices.extend(part.vertices);
        out.indices.extend(part.indices.into_iter().map(|i| i + offset));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normals_match_winding(mesh: &Mesh) -> bool {
        for tri in mesh.indices.chunks_exact(3) {
            let a = mesh.vertices[tri[0] as usize];
            let b = mesh.vertices[tri[1] as usize];
            let c = mesh.vertices[tri[2] as usize];
            let face = (b.position - a.position).cross(c.position - a.position);
            if face.length() < 1.0e-6 {
                continue;
            }
            if face.normalized().dot(a.normal) < 0.9 {
                return false;
            }
        }
        true
    }

    #[test]
    fn options_and_enum_indices_round_trip() {
        assert_eq!(PRIMITIVE_OPTIONS.len(), 4);
        for (index, _) in PRIMITIVE_OPTIONS.iter().enumerate() {
            assert_eq!(Primitive::from_index(index).index(), index);
        }
        assert_eq!(Primitive::from_index(99), Primitive::File);
        assert!(generate(Primitive::File, 1.0, 8).is_empty());
    }

    #[test]
    fn plane_has_a_full_uv_grid_and_an_upward_normal() {
        let mesh = generate(Primitive::Plane, 2.0, 2);
        assert_eq!(mesh.vertices.len(), 9);
        assert_eq!(mesh.triangle_count(), 8);
        assert!(mesh.vertices.iter().all(|v| v.normal == Vec3::Y));
        assert!(mesh.vertices.iter().all(|v| (0.0..=1.0).contains(&v.uv[0])));
        assert!(mesh.vertices.iter().all(|v| (0.0..=1.0).contains(&v.uv[1])));
        let (min, max) = mesh.bounds().unwrap();
        assert!((min.x + 1.0).abs() < 1e-6 && (max.z - 1.0).abs() < 1e-6);
        assert!(normals_match_winding(&mesh));
    }

    #[test]
    fn cube_has_six_uv_faces_with_outward_normals() {
        let mesh = generate(Primitive::Cube, 2.0, 4);
        assert_eq!(mesh.vertices.len(), 24);
        assert_eq!(mesh.triangle_count(), 12);
        assert!(normals_match_winding(&mesh));
        let (min, max) = mesh.bounds().unwrap();
        assert!((min.x + 1.0).abs() < 1e-6 && (max.y - 1.0).abs() < 1e-6);
        for v in &mesh.vertices {
            assert_eq!(v.normal.x.abs() + v.normal.y.abs() + v.normal.z.abs(), 1.0);
            assert!(v.position.x.abs() <= 1.0 + 1e-6);
        }
    }

    #[test]
    fn sphere_is_smooth_closed_and_uv_mapped() {
        let mesh = generate(Primitive::Sphere, 2.0, 16);
        assert_eq!(mesh.triangle_count(), 16 * 8 * 2);
        assert!(normals_match_winding(&mesh));
        assert!(mesh.vertices.iter().all(|v| (v.normal.length() - 1.0).abs() < 1e-5));
        let (min, max) = mesh.bounds().unwrap();
        assert!((max.y - 1.0).abs() < 1e-6 && (min.y + 1.0).abs() < 1e-6);
        assert!((max.x - 1.0).abs() < 1e-5);
        assert!(mesh.vertices.iter().all(|v| (0.0..=1.0).contains(&v.uv[0])));
    }
}
