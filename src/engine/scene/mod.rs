//! A 3D scene rendered on the CPU.
//!
//! Noda composites in 3D the way a compositor does, not the way a game engine
//! does: the scene is **not** a separate world living beside the graph. It is a
//! reading of the graph itself. `ScanlineRender` walks its own upstream inputs,
//! collects the `Camera3D`, `Card3D` and `Transform3D` nodes it finds, compiles
//! them into a scene, and rasterises that into an ordinary
//! [`Image`](super::Image). A 2D comp and a 3D comp are therefore the same
//! document, the same undo stack and the same `Arc<Image>` render contract;
//! nothing in the evaluator changes.
//!
//! The module is split so each layer can be tested on its own:
//!
//! * [`math`] — `Vec3`, `Vec4`, `Mat4`, Euler angles, `look_at`.
//! * [`camera`] — a lens described by focal length and film back, and the
//!   projection derived from it.
//! * [`raster`] — the scanline rasteriser: near-plane clipping, a depth test,
//!   perspective-correct texturing, premultiplied alpha and supersampling.
//! * [`compile`] — the scene compiler: walks a graph subgraph into card,
//!   camera and light instances, folding parent transforms as it goes.
//! * [`mesh`] — the shared OBJ/glTF geometry container.
//! * [`icons`] — the embedded camera and light icon meshes.
//! * [`model`] — the imported-model type and its sampled animation.
//! * [`import`] — the one entry point that picks a loader by extension.
//! * [`gltf`] — a GLB and text glTF reader.
//! * [`obj`] — a Wavefront OBJ/MTL reader.
//! * [`fbx_model`] — an FBX mesh, material and transform-animation reader.
//! * [`material`] — the metallic/roughness material and its BRDF.
//! * [`hdri`] — float equirectangular environment maps and diffuse irradiance.
//! * [`gpu`] — the opt-in offscreen `wgpu` backend.
//!
//! The CPU rasteriser remains the default and the reference: it keeps results
//! bit-exact, works in a headless range render, and is what GPU output is
//! measured against. [`gpu`] adds an opt-in offscreen `wgpu` backend for the
//! same compiled scene; it renders into a texture and reads back into an
//! ordinary image rather than taking over eframe's `glow` viewer preview.
//! Fyrox (MIT) was studied for technique, as Blender was for the colour work,
//! but is not linked or vendored. See `NOTICE` for that attribution.

pub mod bend;
pub mod alembic;
pub mod camera;
pub mod compile;
pub mod fbx_model;
pub mod gltf;
pub mod gpu;
pub mod hdri;
pub mod icons;
pub mod import;
pub mod material;
pub mod math;
pub mod mesh;
pub mod model;
pub mod obj;
pub mod particle_gpu;
pub mod particle_render;
pub mod particle_system;
pub mod particles;
pub mod primitives;
pub mod radiance;
pub mod raster;
pub mod volume;
pub mod volume_gpu;
pub mod text_mesh;

pub use alembic::{load_abc, parse_abc};
pub use bend::{Bend, BendAxis};
pub use camera::{Camera, Projection, DEFAULT_APERTURE_MM, DEFAULT_FOCAL_MM, PROJECTION_OPTIONS};
pub use compile::{
    camera_from_node, card_world, card_world_with_aspect, compile, compile_with_aspect,
    light_world, material_from_node, scene_camera, scene_cube_reference, text_image, text_world,
    transform_world, CubeReference, CompiledCamera, CompiledCard, CompiledEmitter, CompiledLight,
    CompiledModel, CompiledProjector, CompiledText, CompiledTransform, CompiledVolume, LightKind,
    LightLinkMode, ScenePlan, TextStyle,
};
pub use fbx_model::{load_fbx, parse_fbx_model};
pub use gltf::{load_glb, load_gltf, parse_glb, parse_gltf};
pub use gpu::{GpuRenderer, GpuSceneError, GpuVolumeDraw};
pub use hdri::HdriMap;
pub use icons::{icon_mesh, IconKind, LIGHT_TYPE_OPTIONS};
pub use import::{load_model, EXTENSIONS as MODEL_EXTENSIONS, FORMAT_SUMMARY as MODEL_FORMATS};
pub use material::{
    environment_diffuse, environment_specular, shade as shade_pbr, Displacement,
    DisplacementDirection, PbrMaterial,
};
pub use math::{Mat4, Vec3, Vec4};
pub use mesh::{parse_obj, Mesh, MeshVertex};
pub use model::{
    AnimNode, Animation, Model, ModelPart, PartAnim, RotateTrack, Vec3Track,
};
pub use obj::{load_obj, parse_mtl, parse_obj_model, MtlLibrary};
pub use particles::{
    billboard_world, billboard_world_rotated, motion_blur_world, sprite_image,
    sprite_world_emitter,
};
pub use particle_system::{
    CpuSimulator, EmitterConfig, ParticleSimulator, SNAPSHOT_INTERVAL, SHAPE_BOX, SHAPE_OPTIONS,
    SHAPE_POINT, SHAPE_SPHERE,
};
pub use primitives::{generate as generate_primitive, Primitive, PRIMITIVE_OPTIONS};
pub use volume::{
    density_unit, frame_path as vdb_frame_path, load_frame as load_vdb_frame, raymarch, wants_grid,
    VolumeCache, VolumeError, VolumeFrame, VolumeGrid, VolumeShading, VolumeTransform, VolumeVoxel,
    EmissionMode, REFERENCE_DENSITY_PEAK,
};
pub(crate) use volume::{raymarch_lit, raymarch_lit_deep, VolumeDeepSamples, VolumeLightContext};
pub use volume_gpu::{build_from_file as build_gpu_volume, GpuVolumeBuffer, GpuVolumeError};
pub use raster::{
    card_in_front_of_volumes, rasterise, rasterise_projected, rasterise_projected_base,
    rasterise_projected_with_depth, rasterise_scene, CardInstance, MeshInstance, ProjectorInstance,
    RasterBase, RasterSettings, VolumeFront,
};
pub use text_mesh::{build as build_text_mesh, TextMeshStyle};
