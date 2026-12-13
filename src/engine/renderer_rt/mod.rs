//! Experimental offline path-tracing renderer.
//!
//! Stage 4 adds GPU-resolved `Rgba32Float` AOV textures and non-blocking
//! GPU→CPU readback on top of the Stage 3 progressive path tracer.

pub mod aov;
pub mod bvh;
pub mod debug;
pub mod error;
pub mod hash;
pub mod hdri;
pub mod job;
pub mod layout;
pub mod path;
pub mod sampling;
pub mod scene;

pub use aov::{
    AovKind, AovReadback, AovResolvePass, AovTexture, AovTextureSet, PathOutputs,
};
pub use aov::AovKind as PathAov;
pub use bvh::{
    build_bvh, Bvh, BvhOptions, BvhPrimitive, Ray, RayHit, DEFAULT_MAX_DEPTH, DEFAULT_MAX_LEAF_SIZE,
};
pub use debug::{RtDebugOutputs, RtDebugPass, RtGpuScene};
pub use error::RenderRtError;
pub use hash::{hash_camera, hash_environment, hash_request, hash_scene, Hash128, StableHasher};
pub use hdri::{EnvSample, RtHdriGpu};
pub use job::{CancellationToken, RenderOptions, RenderProgress, Tile, TilePlan};
pub use path::PathTracer;
pub use sampling::{SampleSequence, SampleSequence as RtSampleSequence};

pub use layout::{
    RtAccumPixelGpu, RtBvhNodeGpu, RtCameraGpu, RtInstanceGpu, RtLightGpu, RtMaterialGpu,
    RtRenderParamsGpu, RtResolveParamsGpu, RtSceneInfoGpu, RtTriangleGpu, RtVertexGpu,
    MAX_RT_CDF_SAMPLES, MAX_RT_LIGHTS, MAX_RT_MATERIALS,
};
pub use scene::{
    RtGeometry, RtGpuData, RtInstanceCpu, RtPreparedScene, RtSceneCpu, RtTriangleCpu, RtVertexCpu,
};
