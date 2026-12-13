//! CPU-side scene snapshot for the ray-tracing prototype.
//!
//! Stage 2 consumes compiled model meshes only. Cards, particles, volumes and
//! text meshes stay on the scanline path until Stage 3.

use glam::{Mat4, Vec3};

use super::bvh::{build_bvh, Bvh, BvhOptions, BvhPrimitive};
use super::layout::{
    RtBvhNodeGpu, RtCameraGpu, RtInstanceGpu, RtLightGpu, RtMaterialGpu, RtRenderParamsGpu,
    RtTriangleGpu, RtVertexGpu,
};

#[derive(Clone, Debug)]
pub struct RtVertexCpu {
    pub position: Vec3,
    pub normal: Vec3,
    pub uv: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
pub struct RtTriangleCpu {
    pub indices: [u32; 3],
    pub material: u32,
}

#[derive(Clone, Debug)]
pub struct RtGeometry {
    pub name: String,
    pub vertices: Vec<RtVertexCpu>,
    pub triangles: Vec<RtTriangleCpu>,
}

#[derive(Clone, Debug)]
pub struct RtInstanceCpu {
    pub geometry: u32,
    pub world: Mat4,
    pub object_id: u32,
    pub material_override: u32,
}

#[derive(Clone, Debug, Default)]
pub struct RtSceneCpu {
    pub geometries: Vec<RtGeometry>,
    pub instances: Vec<RtInstanceCpu>,
    pub materials: Vec<RtMaterialGpu>,
    pub lights: Vec<RtLightGpu>,
}

#[derive(Clone, Debug, Default)]
pub struct RtGpuData {
    pub vertices: Vec<RtVertexGpu>,
    pub triangles: Vec<RtTriangleGpu>,
    pub blas_nodes: Vec<RtBvhNodeGpu>,
    pub blas_order: Vec<u32>,
    pub instances: Vec<RtInstanceGpu>,
    pub tlas_nodes: Vec<RtBvhNodeGpu>,
    pub tlas_order: Vec<u32>,
    pub blas_roots: Vec<u32>,
    pub materials: Vec<RtMaterialGpu>,
    pub lights: Vec<RtLightGpu>,
}

#[derive(Clone, Debug)]
pub struct RtPreparedScene {
    pub gpu: RtGpuData,
    pub blas_count: usize,
    pub instance_count: usize,
}

impl RtSceneCpu {
    /// Build the meshes of a compiled Noda scene into simple CPU geometry.
    pub fn from_scene_plan(plan: &crate::engine::scene::ScenePlan) -> Self {
        let mut out = RtSceneCpu::default();
        for model in &plan.models {
            for part in &model.model.parts {
                if part.mesh.indices.len() < 3 || part.mesh.vertices.is_empty() {
                    continue;
                }
                let geometry_id = out.geometries.len() as u32;
                let material = model.material.as_ref().unwrap_or(&part.material);
                let material_id = out.materials.len() as u32;
                out.materials.push(RtMaterialGpu {
                    base_color: material.base_color,
                    emissive: [
                        material.emissive[0],
                        material.emissive[1],
                        material.emissive[2],
                        material.reflection.clamp(0.0, 1.0),
                    ],
                    params: [
                        material.metallic.clamp(0.0, 1.0),
                        material.roughness.clamp(0.015, 1.0),
                        0.0,
                        material.alpha_cutoff.unwrap_or(-1.0),
                    ],
                    textures: [0; 4],
                    flags: [if material.double_sided { 1 } else { 0 }, 0, 0, 0],
                });
                out.geometries.push(RtGeometry {
                    name: format!("{}:{}", model.name, part.mesh.name),
                    vertices: part
                        .mesh
                        .vertices
                        .iter()
                        .map(|v| RtVertexCpu {
                            position: vec3(v.position),
                            normal: vec3(v.normal),
                            uv: v.uv,
                        })
                        .collect(),
                    triangles: part
                        .mesh
                        .indices
                        .chunks_exact(3)
                        .map(|index| RtTriangleCpu {
                            indices: [index[0], index[1], index[2]],
                            material: material_id,
                        })
                        .collect(),
                });
                out.instances.push(RtInstanceCpu {
                    geometry: geometry_id,
                    world: mat4_from_noda(&(model.world * part.world)),
                    object_id: model.node as u32,
                    material_override: 0,
                });
            }
        }
        for light in &plan.lights {
            out.lights.push(light_from_compiled(light));
        }
        out
    }

    /// Build one BLAS per geometry, one TLAS over the instances, and flatten
    /// everything into the GPU layout used by the WGSL debug pass.
    pub fn prepare(&self, options: BvhOptions) -> RtPreparedScene {
        let mut gpu = RtGpuData::default();
        gpu.materials = self.materials.clone();
        gpu.lights = self.lights.clone();
        let mut blas_roots = Vec::with_capacity(self.geometries.len());

        for geometry in &self.geometries {
            let vertex_offset = gpu.vertices.len() as u32;
            let triangle_offset = gpu.triangles.len() as u32;

            gpu.vertices
                .extend(geometry.vertices.iter().map(|v| RtVertexGpu {
                    position: [v.position.x, v.position.y, v.position.z, 0.0],
                    normal: [v.normal.x, v.normal.y, v.normal.z, 0.0],
                    uv: [v.uv[0], v.uv[1], 0.0, 0.0],
                }));
            gpu.triangles
                .extend(geometry.triangles.iter().map(|t| RtTriangleGpu {
                    indices: [
                        vertex_offset + t.indices[0],
                        vertex_offset + t.indices[1],
                        vertex_offset + t.indices[2],
                        t.material,
                    ],
                }));

            let mut primitives = Vec::with_capacity(geometry.triangles.len());
            for (id, triangle) in geometry.triangles.iter().enumerate() {
                let a = geometry.vertices[triangle.indices[0] as usize].position;
                let b = geometry.vertices[triangle.indices[1] as usize].position;
                let c = geometry.vertices[triangle.indices[2] as usize].position;
                primitives.push(BvhPrimitive::new(
                    id as u32,
                    a.min(b).min(c),
                    a.max(b).max(c),
                ));
            }

            let bvh = build_bvh(primitives, options);
            blas_roots.push(append_bvh(
                &mut gpu.blas_nodes,
                &mut gpu.blas_order,
                &bvh,
                triangle_offset,
            ));
        }

        let mut instance_primitives = Vec::with_capacity(self.instances.len());
        for (id, instance) in self.instances.iter().enumerate() {
            if let Some(geometry) = self.geometries.get(instance.geometry as usize) {
                let mut min = Vec3::splat(f32::INFINITY);
                let mut max = Vec3::splat(f32::NEG_INFINITY);
                for vertex in &geometry.vertices {
                    min = min.min(vertex.position);
                    max = max.max(vertex.position);
                }
                let world_min = transform_aabb(min, max, instance.world);
                min = world_min.0;
                max = world_min.1;
                instance_primitives.push(BvhPrimitive::new(id as u32, min, max));
            }
        }
        let tlas = build_bvh(instance_primitives, options);
        let tlas_root = append_bvh(&mut gpu.tlas_nodes, &mut gpu.tlas_order, &tlas, 0);
        let _ = tlas_root;

        gpu.instances
            .extend(self.instances.iter().enumerate().map(|(id, instance)| {
                let world_to_local = instance.world.inverse();
                RtInstanceGpu {
                    world_to_local: mat4_cols(&world_to_local),
                    local_to_world: mat4_cols(&instance.world),
                    ids: [
                        blas_roots
                            .get(instance.geometry as usize)
                            .copied()
                            .unwrap_or(0),
                        instance.object_id,
                        instance.material_override,
                        id as u32,
                    ],
                }
            }));
        gpu.blas_roots = blas_roots;

        RtPreparedScene {
            gpu,
            blas_count: self.geometries.len(),
            instance_count: self.instances.len(),
        }
    }
}

fn append_bvh(
    nodes: &mut Vec<RtBvhNodeGpu>,
    order: &mut Vec<u32>,
    bvh: &Bvh,
    primitive_offset: u32,
) -> u32 {
    let node_offset = nodes.len() as u32;
    let order_offset = order.len() as u32;

    for mut node in bvh.nodes.iter().copied() {
        if node.meta[1] == 0 {
            if node.meta[0] != 0 || node.meta[3] != 0 {
                node.meta[0] = node.meta[0].wrapping_add(node_offset);
                node.meta[3] = node.meta[3].wrapping_add(node_offset);
            }
        } else {
            node.meta[0] = node.meta[0].wrapping_add(order_offset);
        }
        nodes.push(node);
    }
    order.extend(bvh.order.iter().map(|id| id.wrapping_add(primitive_offset)));
    bvh.root.wrapping_add(node_offset)
}

fn transform_aabb(min: Vec3, max: Vec3, world: Mat4) -> (Vec3, Vec3) {
    let mut out_min = Vec3::splat(f32::INFINITY);
    let mut out_max = Vec3::splat(f32::NEG_INFINITY);
    for x in [min.x, max.x] {
        for y in [min.y, max.y] {
            for z in [min.z, max.z] {
                let p = world.transform_point3(Vec3::new(x, y, z));
                out_min = out_min.min(p);
                out_max = out_max.max(p);
            }
        }
    }
    (out_min, out_max)
}

fn light_from_compiled(light: &crate::engine::scene::CompiledLight) -> RtLightGpu {
    use crate::engine::scene::LightKind;

    let kind = match light.kind {
        LightKind::Point => 0u32,
        LightKind::Direct => 1,
        LightKind::Ambient => 2,
        LightKind::Planar => 3,
        LightKind::Spot => 4,
        LightKind::Hdri => 5,
    };
    let position = light
        .world
        .transform_point(crate::engine::scene::Vec3::ZERO);
    let direction = light.world.transform_vector(crate::engine::scene::Vec3::Z);
    let outer = light.spot_angle.clamp(1.0, 89.0).to_radians().cos();
    RtLightGpu {
        position: [position.x, position.y, position.z, 0.0],
        direction: [direction.x, direction.y, direction.z, 0.0],
        colour_intensity: [
            light.colour[0],
            light.colour[1],
            light.colour[2],
            light.intensity,
        ],
        params: [
            light.range,
            outer,
            light.spot_penumbra,
            light.area_width.max(light.area_height),
        ],
        flags: [kind, 0, 0, if light.cast_shadow { 1 } else { 0 }],
    }
}

fn vec3(v: crate::engine::scene::math::Vec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// Noda matrices are row-major; `glam` and WGSL are column-major.
pub fn mat4_from_noda(m: &crate::engine::scene::math::Mat4) -> Mat4 {
    let mut cols = [0.0f32; 16];
    for row in 0..4 {
        for col in 0..4 {
            cols[col * 4 + row] = m.0[row][col];
        }
    }
    Mat4::from_cols_array(&cols)
}

fn mat4_cols(m: &Mat4) -> [[f32; 4]; 4] {
    m.to_cols_array_2d()
}

impl RtCameraGpu {
    pub fn from_camera(
        camera: &crate::engine::scene::Camera,
        width: u32,
        height: u32,
        frame: i32,
    ) -> Self {
        let (right, up, forward) = camera.basis();
        let position = camera.position();
        let aspect = (width as f32 / height.max(1) as f32).max(1.0e-4);
        let focal = camera.focal.max(1.0e-3);
        let aperture = camera.aperture.max(1.0e-3);
        let tan_half_x = aperture / (2.0 * focal);
        let tan_half_y = tan_half_x / aspect;
        Self {
            origin: [position.x, position.y, position.z, frame as f32],
            forward: [forward.x, forward.y, forward.z, 0.0],
            right: [right.x, right.y, right.z, 0.0],
            up: [up.x, up.y, up.z, 0.0],
            lens: [tan_half_x, tan_half_y, camera.near, camera.far],
            viewport: [width, height, 8, 8],
            hashes: [0; 4],
        }
    }
}

impl RtRenderParamsGpu {
    pub fn debug(width: u32, height: u32) -> Self {
        Self {
            viewport: [width, height, 8, 8],
            tile: [0, 0, 0, 1],
            samples: [0, 0, 0, 0],
            scene_hash: [0; 4],
            camera_hash: [0; 4],
            environment: [0; 4],
        }
    }
}

#[cfg(test)]
pub fn quad_test_scene() -> RtSceneCpu {
    RtSceneCpu {
        geometries: vec![RtGeometry {
            name: "quad".to_string(),
            vertices: vec![
                RtVertexCpu {
                    position: Vec3::new(-1.0, -1.0, -3.0),
                    normal: Vec3::Z,
                    uv: [0.0, 0.0],
                },
                RtVertexCpu {
                    position: Vec3::new(1.0, -1.0, -3.0),
                    normal: Vec3::Z,
                    uv: [1.0, 0.0],
                },
                RtVertexCpu {
                    position: Vec3::new(1.0, 1.0, -3.0),
                    normal: Vec3::Z,
                    uv: [1.0, 1.0],
                },
                RtVertexCpu {
                    position: Vec3::new(-1.0, 1.0, -3.0),
                    normal: Vec3::Z,
                    uv: [0.0, 1.0],
                },
            ],
            triangles: vec![
                RtTriangleCpu {
                    indices: [0, 1, 2],
                    material: 0,
                },
                RtTriangleCpu {
                    indices: [0, 2, 3],
                    material: 0,
                },
            ],
        }],
        instances: vec![RtInstanceCpu {
            geometry: 0,
            world: Mat4::IDENTITY,
            object_id: 1,
            material_override: 0,
        }],
        materials: vec![RtMaterialGpu {
            base_color: [0.8, 0.8, 0.8, 1.0],
            emissive: [0.0; 4],
            params: [0.0, 0.8, 0.0, -1.0],
            textures: [0; 4],
            flags: [0; 4],
        }],
        lights: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::scene::Camera;

    fn quad_scene() -> RtSceneCpu {
        quad_test_scene()
    }

    #[test]
    fn prepare_builds_tlas_blas_and_gpu_layout() {
        let prepared = quad_scene().prepare(BvhOptions::default());
        assert_eq!(prepared.instance_count, 1);
        assert_eq!(prepared.blas_count, 1);
        assert_eq!(prepared.gpu.vertices.len(), 4);
        assert_eq!(prepared.gpu.triangles.len(), 2);
        assert_eq!(prepared.gpu.instances.len(), 1);
        assert!(!prepared.gpu.blas_nodes.is_empty());
        assert!(!prepared.gpu.tlas_nodes.is_empty());
    }

    #[test]
    fn camera_layout_uses_world_basis_and_tan_half_fov() {
        let camera = Camera::at(crate::engine::scene::Vec3::new(0.0, 1.0, 2.0));
        let gpu = RtCameraGpu::from_camera(&camera, 192, 108, 7);
        assert!((gpu.origin[0] - 0.0).abs() < 1.0e-5);
        assert!((gpu.origin[1] - 1.0).abs() < 1.0e-5);
        assert!((gpu.origin[2] - 2.0).abs() < 1.0e-5);
        assert!((gpu.forward[2] + 1.0).abs() < 1.0e-5);
        assert!(gpu.lens[0] > 0.0);
        assert!(gpu.lens[1] > 0.0);
        assert_eq!(gpu.viewport[0], 192);
        assert_eq!(gpu.viewport[1], 108);
    }
}
