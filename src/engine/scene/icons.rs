//! Camera and light icon meshes used by the 3D viewport.
//!
//! The supplied source files ship in `3DIcons/` next to the compositor. They
//! are embedded at compile time so the portable build needs no extra files: a
//! light, camera or projector placed in a graph always has its icon. The older
//! lights use the OBJ meshes, Spot uses a generated cone, and the camera,
//! projector and VDB volume use the supplied `Camera.glb`, `3DProjector.glb`
//! and `VDBIcon.glb`. The viewport
//! joins paired triangles back into quad outlines so no false diagonal appears
//! in the wireframe. Meshes are parsed once, lazily, on first use.

use std::sync::OnceLock;

use super::gltf::parse_glb;
use super::math::Vec3;
use super::mesh::{parse_obj, Mesh, MeshVertex};

const CAMERA_GLB: &[u8] = include_bytes!("../../../3DIcons/Camera.glb");
const PROJECTOR_GLB: &[u8] = include_bytes!("../../../3DIcons/3DProjector.glb");
const VDB_GLB: &[u8] = include_bytes!("../../../3DIcons/VDBIcon.glb");
const POINT_LIGHT_OBJ: &str = include_str!("../../../3DIcons/PointLight.obj");
const DIRECT_LIGHT_OBJ: &str = include_str!("../../../3DIcons/DirectLight.obj");
const AMBIENT_LIGHT_OBJ: &str = include_str!("../../../3DIcons/AmblightLight.obj");
const PLANAR_LIGHT_OBJ: &str = include_str!("../../../3DIcons/PlanarLight.obj");

/// The five light types share one node; the enum parameter picks the icon and
/// the light's shading behaviour.
pub const LIGHT_TYPE_OPTIONS: &[&str] = &["Point", "Direct", "Ambient", "Area", "Spot", "HDRI"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconKind {
    Camera,
    /// Camera-like projector drawn from the supplied `3DProjector.glb`.
    Projector,
    /// Sparse volume marker drawn from the supplied `VDBIcon.glb`.
    Vdb,
    PointLight,
    DirectLight,
    AmbientLight,
    PlanarLight,
    SpotLight,
    /// A generated wireframe sphere marking the emitter of 3D Particles.
    Emitter,
}

impl IconKind {
    /// Map a `Light3D` enum parameter index to its icon.
    pub fn from_light_index(index: usize) -> Self {
        match index {
            1 => IconKind::DirectLight,
            2 => IconKind::AmbientLight,
            3 => IconKind::PlanarLight,
            4 => IconKind::SpotLight,
            _ => IconKind::PointLight,
        }
    }
}

/// A small wireframe cone for the Spot light. No supplied OBJ exists for this
/// new type, so the icon is generated here and embedded like the parsed meshes.
fn spot_icon_mesh() -> Mesh {
    const SEGMENTS: usize = 16;
    const RADIUS: f32 = 0.35;
    const DEPTH: f32 = -0.7;
    let mut mesh = Mesh {
        name: "SpotLight".into(),
        ..Mesh::default()
    };
    mesh.vertices.push(MeshVertex {
        position: Vec3::ZERO,
        normal: Vec3::new(0.0, 0.0, -1.0),
        uv: [0.5, 0.5],
    });
    for i in 0..SEGMENTS {
        let angle = i as f32 * std::f32::consts::TAU / SEGMENTS as f32;
        let dir = Vec3::new(angle.cos(), angle.sin(), 0.0);
        mesh.vertices.push(MeshVertex {
            position: Vec3::new(dir.x * RADIUS, dir.y * RADIUS, DEPTH),
            normal: dir,
            uv: [(i as f32 + 0.5) / SEGMENTS as f32, 1.0],
        });
    }
    let base = mesh.vertices.len() as u32;
    mesh.vertices.push(MeshVertex {
        position: Vec3::new(0.0, 0.0, DEPTH),
        normal: Vec3::new(0.0, 0.0, -1.0),
        uv: [0.5, 0.5],
    });
    for i in 0..SEGMENTS {
        let a = i as u32 + 1;
        let b = ((i + 1) % SEGMENTS) as u32 + 1;
        mesh.indices.extend_from_slice(&[0, a, b]);
        mesh.indices.extend_from_slice(&[base, b, a]);
    }
    mesh
}

/// A small wireframe sphere for 3D Particles. No supplied mesh exists, so the
/// emitter gets the same generated treatment as the Spot light icon.
fn sphere_icon_mesh() -> Mesh {
    const RINGS: usize = 8;
    const SEGMENTS: usize = 16;
    const RADIUS: f32 = 0.5;
    let mut mesh = Mesh {
        name: "Emitter".into(),
        ..Mesh::default()
    };
    for ring in 0..=RINGS {
        let phi = ring as f32 * std::f32::consts::PI / RINGS as f32;
        let y = phi.cos() * RADIUS;
        let r = phi.sin() * RADIUS;
        for seg in 0..SEGMENTS {
            let theta = seg as f32 * std::f32::consts::TAU / SEGMENTS as f32;
            let normal = Vec3::new(r * theta.cos(), y, r * theta.sin()).normalized();
            mesh.vertices.push(MeshVertex {
                position: normal * RADIUS,
                normal,
                uv: [seg as f32 / SEGMENTS as f32, ring as f32 / RINGS as f32],
            });
        }
    }
    for ring in 0..RINGS {
        for seg in 0..SEGMENTS {
            let a = (ring * SEGMENTS + seg) as u32;
            let b = (ring * SEGMENTS + (seg + 1) % SEGMENTS) as u32;
            let c = ((ring + 1) * SEGMENTS + seg) as u32;
            let d = ((ring + 1) * SEGMENTS + (seg + 1) % SEGMENTS) as u32;
            mesh.indices.extend_from_slice(&[a, b, d, a, d, c]);
        }
    }
    mesh
}

/// Flatten a supplied GLB icon into the same indexed mesh the OBJ loader
/// produces. Node transforms are baked in, so the icon draws in its authored
/// orientation and the viewport's normalisation only controls its final size.
fn glb_icon_mesh(bytes: &'static [u8], name: &str) -> Mesh {
    let model = parse_glb(bytes).expect("embedded GLB icon must parse");
    let mut mesh = Mesh::default();
    mesh.name = name.into();
    for part in model.parts {
        let part = part.mesh.transformed(&part.world);
        let base = mesh.vertices.len() as u32;
        mesh.vertices.extend(part.vertices);
        mesh.indices
            .extend(part.indices.into_iter().map(|i| i + base));
    }
    mesh
}

fn camera_icon_mesh() -> Mesh {
    glb_icon_mesh(CAMERA_GLB, "Camera")
}

fn projector_icon_mesh() -> Mesh {
    glb_icon_mesh(PROJECTOR_GLB, "Projector")
}

fn vdb_icon_mesh() -> Mesh {
    glb_icon_mesh(VDB_GLB, "Vdb")
}

/// A parsed, immutable icon mesh. Blending modes and colours are applied by
/// the viewport at draw time, so one shared mesh serves every instance.
pub fn icon_mesh(kind: IconKind) -> &'static Mesh {
    static CAMERA: OnceLock<Mesh> = OnceLock::new();
    static PROJECTOR: OnceLock<Mesh> = OnceLock::new();
    static VDB: OnceLock<Mesh> = OnceLock::new();
    static POINT: OnceLock<Mesh> = OnceLock::new();
    static DIRECT: OnceLock<Mesh> = OnceLock::new();
    static AMBIENT: OnceLock<Mesh> = OnceLock::new();
    static PLANAR: OnceLock<Mesh> = OnceLock::new();
    static SPOT: OnceLock<Mesh> = OnceLock::new();
    static EMITTER: OnceLock<Mesh> = OnceLock::new();
    let (cell, obj) = match kind {
        IconKind::Camera => (&CAMERA, None),
        IconKind::Projector => (&PROJECTOR, None),
        IconKind::Vdb => (&VDB, None),
        IconKind::PointLight => (&POINT, Some(POINT_LIGHT_OBJ)),
        IconKind::DirectLight => (&DIRECT, Some(DIRECT_LIGHT_OBJ)),
        IconKind::AmbientLight => (&AMBIENT, Some(AMBIENT_LIGHT_OBJ)),
        IconKind::PlanarLight => (&PLANAR, Some(PLANAR_LIGHT_OBJ)),
        IconKind::SpotLight => (&SPOT, None),
        IconKind::Emitter => (&EMITTER, None),
    };
    cell.get_or_init(|| {
        if kind == IconKind::Camera {
            camera_icon_mesh()
        } else if kind == IconKind::Projector {
            projector_icon_mesh()
        } else if kind == IconKind::Vdb {
            vdb_icon_mesh()
        } else if kind == IconKind::SpotLight {
            spot_icon_mesh()
        } else if kind == IconKind::Emitter {
            sphere_icon_mesh()
        } else {
            parse_obj(obj.expect("embedded light OBJ icon"))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_icon_uses_the_supplied_glb_quads() {
        let model = parse_glb(CAMERA_GLB).expect("Camera.glb must parse");
        let expected_triangles: usize = model.parts.iter().map(|p| p.mesh.triangle_count()).sum();
        let icon = icon_mesh(IconKind::Camera);
        assert_eq!(icon.name, "Camera");
        assert_eq!(icon.triangle_count(), expected_triangles);
        assert!(icon.triangle_count() >= 20, "camera GLB should carry real geometry");

        // Blender exports each quad as two triangles sharing one diagonal.
        // The viewport needs those paired triangles to draw a quad outline.
        let pairs = icon
            .indices
            .chunks_exact(6)
            .filter(|c| {
                let a = [c[0] as usize, c[1] as usize, c[2] as usize];
                let b = [c[3] as usize, c[4] as usize, c[5] as usize];
                a.iter().filter(|v| b.contains(v)).count() == 2
            })
            .count();
        assert!(pairs > 0, "the supplied camera icon should contain quad pairs");
    }

    #[test]
    fn particle_emitter_icon_is_a_sphere() {
        let icon = icon_mesh(IconKind::Emitter);
        assert_eq!(icon.name, "Emitter");
        assert_eq!(icon.triangle_count(), 8 * 16 * 2);
        assert!(!icon.vertices.is_empty());
        let radius = icon
            .vertices
            .iter()
            .map(|v| (v.position.x.powi(2) + v.position.y.powi(2) + v.position.z.powi(2)).sqrt())
            .fold(0.0_f32, f32::max);
        assert!((radius - 0.5).abs() < 1e-4, "emitter icon radius {radius}");
    }

    #[test]
    fn projector_icon_uses_the_supplied_glb() {
        let model = parse_glb(PROJECTOR_GLB).expect("3DProjector.glb must parse");
        let expected_triangles: usize = model.parts.iter().map(|p| p.mesh.triangle_count()).sum();
        let icon = icon_mesh(IconKind::Projector);
        assert_eq!(icon.name, "Projector");
        assert_eq!(icon.triangle_count(), expected_triangles);
        assert!(icon.triangle_count() > 10, "projector GLB should carry real geometry");
        let camera = icon_mesh(IconKind::Camera);
        assert_ne!(icon.vertices.len(), camera.vertices.len());
    }

    #[test]
    fn vdb_icon_uses_the_supplied_glb() {
        let model = parse_glb(VDB_GLB).expect("VDBIcon.glb must parse");
        let expected_triangles: usize = model.parts.iter().map(|p| p.mesh.triangle_count()).sum();
        let icon = icon_mesh(IconKind::Vdb);
        assert_eq!(icon.name, "Vdb");
        assert_eq!(icon.triangle_count(), expected_triangles);
        assert!(icon.triangle_count() >= 10, "VDB GLB should carry real geometry");
    }

    #[test]
    fn every_embedded_icon_parses_to_real_geometry() {
        for kind in [
            IconKind::Camera,
            IconKind::Projector,
            IconKind::Vdb,
            IconKind::Emitter,
            IconKind::PointLight,
            IconKind::DirectLight,
            IconKind::AmbientLight,
            IconKind::PlanarLight,
            IconKind::SpotLight,
        ] {
            let mesh = icon_mesh(kind);
            assert!(!mesh.is_empty(), "{kind:?} produced no triangles");
            assert!(mesh.triangle_count() > 10, "{kind:?} is too small");
            assert!(mesh
                .vertices
                .iter()
                .all(|v| v.position.is_finite() && v.normal.is_finite()));
        }
    }

    #[test]
    fn light_indices_select_all_five_icons() {
        assert_eq!(IconKind::from_light_index(0), IconKind::PointLight);
        assert_eq!(IconKind::from_light_index(1), IconKind::DirectLight);
        assert_eq!(IconKind::from_light_index(2), IconKind::AmbientLight);
        assert_eq!(IconKind::from_light_index(3), IconKind::PlanarLight);
        assert_eq!(IconKind::from_light_index(4), IconKind::SpotLight);
        assert_eq!(IconKind::from_light_index(99), IconKind::PointLight);
    }
}
