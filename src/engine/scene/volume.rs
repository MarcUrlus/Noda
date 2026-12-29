//! Sparse volumetric grids imported from OpenVDB files.
//!
//! Embergen, Houdini and Blender write `.vdb` frame sequences: each file is a
//! sparse 3D tree of scalar or vector grids with its own transform. This module
//! reads those grids through a native Rust reader, keeps a bounded cache of the
//! frames a comp actually visits, and hands the renderer plain numeric data.
//! It deliberately does no shading: a VDB stores density, temperature or
//! velocity fields, not a look.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;
use vdb_rs::ParseError;

use super::camera::Camera;
use super::compile::{CompiledLight, LightKind};
use super::math::{Mat4, Vec3, Vec4};
use super::raster::{light_samples, shadow_visibility, Occluder};
use crate::model::NodeId;

/// One entry from a sparse grid: an active tile or a leaf voxel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeVoxel {
    /// Grid-space coordinate of the sample.
    pub coord: [i32; 3],
    pub value: f32,
    /// `8` for an active tile, `1` for a leaf voxel.
    pub scale: f32,
}

/// One entry from a sparse vector grid: an active tile or a leaf voxel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeVectorVoxel {
    /// Grid-space coordinate of the sample.
    pub coord: [i32; 3],
    pub value: [f32; 3],
    /// `8` for an active tile, `1` for a leaf voxel.
    pub scale: f32,
}

/// A scalar or vector grid from one VDB frame.
#[derive(Clone, Debug)]
pub struct VolumeGrid {
    pub name: String,
    pub grid_type: String,
    pub bbox_min: [i32; 3],
    pub bbox_max: [i32; 3],
    /// Active voxel count recorded by the file, with tiles expanded.
    pub voxel_count: i64,
    pub half_float: bool,
    /// True when the grid's values were decoded. Scalar grids fill `values`;
    /// vector grids (velocity and similar) fill `vectors`.
    pub sampled: bool,
    pub transform: VolumeTransform,
    pub values: Vec<VolumeVoxel>,
    pub vectors: Vec<VolumeVectorVoxel>,
}

impl VolumeGrid {
    /// Sum of the tree's occupancy, including active tiles expanded to voxels.
    pub fn active_voxels(&self) -> usize {
        self.values
            .iter()
            .map(|v| (v.scale * v.scale * v.scale) as usize)
            .chain(
                self.vectors
                    .iter()
                    .map(|v| (v.scale * v.scale * v.scale) as usize),
            )
            .sum()
    }

    /// True for a decoded three-component grid (for example `velocity`).
    pub fn is_vector(&self) -> bool {
        !self.vectors.is_empty()
    }

    pub fn min_max(&self) -> Option<(f32, f32)> {
        let mut iter = self.values.iter().map(|v| v.value);
        let first = iter.next()?;
        Some(iter.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v))))
    }
}

/// World mapping stored with each grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeTransform {
    pub translation: [f64; 3],
    pub voxel_size: [f64; 3],
}

/// Centre of a grid's active bounds, in the VDB file's own world frame.
///
/// OpenVDB stores an index-to-world `ScaleTranslateMap` per grid, so the world
/// position of a voxel is `translation + index * voxel_size`. The bounds centre
/// is what a uniform `Scale` pivots around: scaling about the origin would make
/// a large imported explosion slide out of frame as it shrinks.
pub fn grid_center(transform: &VolumeTransform, min: [i32; 3], max: [i32; 3]) -> Vec3 {
    Vec3::new(
        (transform.translation[0]
            + (min[0] as f64 + max[0] as f64) * 0.5 * transform.voxel_size[0]) as f32,
        (transform.translation[1]
            + (min[1] as f64 + max[1] as f64) * 0.5 * transform.voxel_size[1]) as f32,
        (transform.translation[2]
            + (min[2] as f64 + max[2] as f64) * 0.5 * transform.voxel_size[2]) as f32,
    )
}

/// Re-pivot a compiled volume's uniform scale around its own bounds centre.
///
/// `parent` already contains the node's scale, so multiplying by the inverse
/// scale recovers the unscaled placement `T * R`. The pivot is expressed in
/// that matrix's *input* space — the VDB file's world frame — because that is
/// the space `center` is measured in. Rotating the pivot first would apply the
/// Z-up correction twice and throw the volume out of frame as soon as `scale`
/// left 1.0, which is exactly the bug this replaced.
pub fn parent_about_center(parent: &Mat4, scale: f32, center: Vec3) -> Mat4 {
    let scale = scale.max(1.0e-4);
    if (scale - 1.0).abs() < 1.0e-6 {
        return *parent;
    }
    let base = *parent * Mat4::scaling(Vec3::splat(1.0 / scale));
    base * Mat4::translation(center)
        * Mat4::scaling(Vec3::splat(scale))
        * Mat4::translation(-center)
}

/// Uniform `Scale` and translation that put a freshly imported volume at the
/// origin with a predictable size.
///
/// VDB files carry their own units: an Embergen explosion is often a couple of
/// hundred units across while a Noda scene is a handful of units wide, so a
/// volume dropped in at `scale = 1` swallows the whole camera. Fitting the largest dimension to
/// [`IMPORT_TARGET_SIZE`] keeps the default 50 mm lens framing it from a few
/// units away, and centring it on the origin means any camera aimed at the
/// origin sees it.
pub const IMPORT_TARGET_SIZE: f32 = 2.0;

/// Returns `(scale, translate)` in node parameter space, fitting the largest
/// grid dimension to [`IMPORT_TARGET_SIZE`].
pub fn import_fit(
    transform: &VolumeTransform,
    min: [i32; 3],
    max: [i32; 3],
    coordinate_system: usize,
) -> (f32, Vec3) {
    import_fit_to(transform, min, max, coordinate_system, IMPORT_TARGET_SIZE)
}

/// Same as [`import_fit`], but fits the largest grid dimension to
/// `target_size` scene units.
///
/// A scene with a `Model3D` Cube passes the Cube's world size here so an
/// imported volume lands at the same scale as the reference object; scenes
/// without one keep the 2-unit default. A non-finite or non-positive target
/// falls back to [`IMPORT_TARGET_SIZE`].
pub fn import_fit_to(
    transform: &VolumeTransform,
    min: [i32; 3],
    max: [i32; 3],
    coordinate_system: usize,
    target_size: f32,
) -> (f32, Vec3) {
    let centre = grid_center(transform, min, max);
    let mut extent = 0.0f32;
    for axis in 0..3 {
        let cells = i64::from(max[axis]) - i64::from(min[axis]) + 1;
        let size = cells.max(0) as f64 * transform.voxel_size[axis].abs();
        extent = extent.max(size as f32);
    }
    if !extent.is_finite() || extent <= 1.0e-4 {
        return (1.0, Vec3::ZERO);
    }
    let target = if target_size.is_finite() && target_size > 1.0e-4 {
        target_size
    } else {
        IMPORT_TARGET_SIZE
    };
    let scale = (target / extent).clamp(1.0e-3, 100.0);
    // The node's translate is applied after the axis correction, so the centre
    // is rotated into the scene's Y-up frame before being cancelled out:
    // `T(-R·c) · S(s) · R` maps `c` to the origin and scales around it.
    let rotated = if coordinate_system == 0 {
        Vec3::new(centre.x, centre.z, -centre.y)
    } else {
        centre
    };
    (scale, -rotated)
}

/// All grids decoded from one numbered VDB file.
#[derive(Clone, Debug)]
pub struct VolumeFrame {
    pub path: PathBuf,
    pub frame: i32,
    pub grids: Vec<VolumeGrid>,
}

impl VolumeFrame {
    pub fn grid(&self, name: &str) -> Option<&VolumeGrid> {
        self.grids.iter().find(|g| g.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Debug)]
pub enum VolumeError {
    Io(std::io::Error),
    Parse(ParseError),
    /// OpenVDB-rs failed to open or decode the archive.
    OpenVdb(String),
    Empty,
}

impl fmt::Display for VolumeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cannot read VDB file: {error}"),
            Self::Parse(error) => write!(f, "cannot parse VDB file: {error}"),
            Self::OpenVdb(error) => write!(f, "cannot decode VDB file: {error}"),
            Self::Empty => f.write_str("VDB file has no grids"),
        }
    }
}

impl std::error::Error for VolumeError {}

impl From<std::io::Error> for VolumeError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<ParseError> for VolumeError {
    fn from(value: ParseError) -> Self {
        Self::Parse(value)
    }
}

/// Read every grid in one `.vdb` file. Scalar grids and three-component
/// vector grids are decoded; any other grid type keeps its descriptor so the
/// UI can list it without pretending to decode values the renderer cannot use.
///
/// This deliberately uses OpenVDB-rs rather than vdb-rs for the actual tree
/// walk. Embergen's BLOSC-compressed frames can make vdb-rs preallocate from a
/// broken descriptor and abort the process; the OpenVDB-rs reader handles the
/// same files and is already used by the GPU path.
pub fn load_frame(path: &Path, frame: i32) -> Result<VolumeFrame, VolumeError> {
    let file = vdb::io::File::open(path).map_err(|e| VolumeError::OpenVdb(e.to_string()))?;
    let any_grids = file
        .read_grids()
        .map_err(|e| VolumeError::OpenVdb(e.to_string()))?;
    if any_grids.is_empty() {
        return Err(VolumeError::Empty);
    }

    let mut grids = Vec::with_capacity(any_grids.len());
    for any in &any_grids {
        let name = any.name().to_string();
        let grid_type = any.grid_type();
        let bbox = any.eval_active_voxel_bbox();
        let bbox_min = [bbox.min.0[0], bbox.min.0[1], bbox.min.0[2]];
        let bbox_max = [bbox.max.0[0], bbox.max.0[1], bbox.max.0[2]];
        let voxel_count = any.active_voxel_count() as i64;

        // Vector grids carry the same index-to-world map as scalar grids, so
        // read the transform from whichever typed tree the archive holds.
        let vector_transform = any
            .as_vec3s()
            .map(|grid| grid.transform())
            .or_else(|| any.as_vec3d().map(|grid| grid.transform()))
            .or_else(|| any.as_vec3i().map(|grid| grid.transform()))
            .map(|transform| VolumeTransform {
                translation: transform.index_to_world_coord(vdb::Coord::origin()).as_array(),
                voxel_size: transform.voxel_size().as_array(),
            });

        if let Some(grid) = any.as_float() {
            let half_float = grid.save_float_as_half();
            let translation = grid
                .transform()
                .index_to_world_coord(vdb::Coord::origin())
                .as_array();
            let voxel_size = grid.transform().voxel_size().as_array();
            let mut values = Vec::with_capacity(voxel_count.max(0) as usize);
            for item in grid.tree().iter_values_on() {
                values.push(VolumeVoxel {
                    coord: [item.bbox.min.0[0], item.bbox.min.0[1], item.bbox.min.0[2]],
                    value: item.value,
                    // OpenVDB levels above 0 are 8^N voxel tiles.
                    scale: 8.0f32.powi(item.level as i32),
                });
            }
            grids.push(VolumeGrid {
                name,
                grid_type,
                bbox_min,
                bbox_max,
                voxel_count,
                half_float,
                sampled: true,
                transform: VolumeTransform {
                    translation,
                    voxel_size,
                },
                values,
                vectors: Vec::new(),
            });
        } else if let Some(transform) = vector_transform {
            let mut vectors = Vec::with_capacity(voxel_count.max(0) as usize);
            if let Some(grid) = any.as_vec3s() {
                for item in grid.tree().iter_values_on() {
                    let v = item.value.0;
                    vectors.push(VolumeVectorVoxel {
                        coord: [item.bbox.min.0[0], item.bbox.min.0[1], item.bbox.min.0[2]],
                        value: [v[0], v[1], v[2]],
                        scale: 8.0f32.powi(item.level as i32),
                    });
                }
            } else if let Some(grid) = any.as_vec3d() {
                for item in grid.tree().iter_values_on() {
                    let v = item.value.0;
                    vectors.push(VolumeVectorVoxel {
                        coord: [item.bbox.min.0[0], item.bbox.min.0[1], item.bbox.min.0[2]],
                        value: [v[0] as f32, v[1] as f32, v[2] as f32],
                        scale: 8.0f32.powi(item.level as i32),
                    });
                }
            } else if let Some(grid) = any.as_vec3i() {
                for item in grid.tree().iter_values_on() {
                    let v = item.value.0;
                    vectors.push(VolumeVectorVoxel {
                        coord: [item.bbox.min.0[0], item.bbox.min.0[1], item.bbox.min.0[2]],
                        value: [v[0] as f32, v[1] as f32, v[2] as f32],
                        scale: 8.0f32.powi(item.level as i32),
                    });
                }
            }
            grids.push(VolumeGrid {
                name,
                grid_type,
                bbox_min,
                bbox_max,
                voxel_count,
                half_float: false,
                sampled: true,
                transform,
                values: Vec::new(),
                vectors,
            });
        } else {
            // Anything else (double, int, bool, point data) keeps only its
            // descriptor so the UI can still list it.
            grids.push(VolumeGrid {
                name,
                grid_type,
                bbox_min,
                bbox_max,
                voxel_count,
                half_float: false,
                sampled: false,
                transform: VolumeTransform {
                    translation: [0.0; 3],
                    voxel_size: [0.0; 3],
                },
                values: Vec::new(),
                vectors: Vec::new(),
            });
        }
    }
    Ok(VolumeFrame {
        path: path.to_path_buf(),
        frame,
        grids,
    })
}

/// Resolve a numbered VDB file the same way FileIn resolves an image
/// sequence: timeline start maps to `first`, then each frame advances by
/// `step` until `last`. Plain paths keep `#` / `%04d` expansion.
pub fn frame_path(
    raw: &str,
    sequence: bool,
    first: i32,
    last: i32,
    step: i32,
    start: i32,
    frame: i32,
) -> String {
    if raw.trim().is_empty() {
        return raw.to_string();
    }
    if !sequence {
        return crate::engine::expand_path(raw, frame);
    }
    let last = last.max(first);
    let step = step.max(1);
    let number = first.saturating_add(frame.saturating_sub(start).saturating_mul(step)).clamp(first, last);
    crate::engine::expand_path(raw, number)
}

/// Interpret the node's comma-separated Grids field. `*` and an empty string
/// both mean every grid in the file.
pub fn wants_grid(filter: &str, name: &str) -> bool {
    let filter = filter.trim();
    filter.is_empty()
        || filter == "*"
        || filter
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case(name))
}

type CacheKey = (PathBuf, i32);

/// A bounded frame cache. Frames are immutable and shared via `Arc`, so a
/// scrub that returns to a recent frame does not reparse a 2–50 MB file.
#[derive(Debug)]
pub struct VolumeCache {
    frames: HashMap<CacheKey, Arc<VolumeFrame>>,
    order: VecDeque<CacheKey>,
    limit: usize,
}

impl VolumeCache {
    pub fn new(limit: usize) -> Self {
        Self {
            frames: HashMap::new(),
            order: VecDeque::new(),
            limit: limit.max(1),
        }
    }

    /// Adapt the cache to the largest Cached Frames setting in the scene.
    /// Shrinking drops the least recently used frames immediately.
    pub fn configure(&mut self, limit: usize) {
        let limit = limit.max(1);
        if limit != self.limit {
            self.limit = limit;
            while self.order.len() > self.limit {
                if let Some(old) = self.order.pop_front() {
                    self.frames.remove(&old);
                }
            }
        }
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn get(&self, path: &Path, frame: i32) -> Option<Arc<VolumeFrame>> {
        self.frames.get(&(path.to_path_buf(), frame)).cloned()
    }

    pub fn load(
        &mut self,
        path: &Path,
        frame: i32,
    ) -> Result<Arc<VolumeFrame>, VolumeError> {
        let key = (path.to_path_buf(), frame);
        if let Some(hit) = self.frames.get(&key) {
            self.order.retain(|k| k != &key);
            self.order.push_back(key);
            return Ok(hit.clone());
        }
        let loaded = Arc::new(load_frame(path, frame)?);
        self.frames.insert(key.clone(), loaded.clone());
        self.order.push_back(key);
        while self.order.len() > self.limit {
            if let Some(old) = self.order.pop_front() {
                self.frames.remove(&old);
            }
        }
        Ok(loaded)
    }

    pub fn clear(&mut self) {
        self.frames.clear();
        self.order.clear();
    }
}

/// A CPU sampling structure over one sparse grid. Small grids are expanded to
/// a dense box for fast trilinear reads; larger ones keep a hash of leaf voxels
/// and a short list of active 8³ tiles.
pub struct VolumeSampler {
    min: [i32; 3],
    max: [i32; 3],
    translation: [f32; 3],
    voxel_size: [f32; 3],
    dense: Option<Dense>,
    sparse: HashMap<[i32; 3], f32>,
    tiles: Vec<([i32; 3], f32)>,
}

struct Dense {
    data: Vec<f32>,
    dims: [usize; 3],
    origin: [i32; 3],
}

impl Dense {
    fn set(&mut self, coord: [i32; 3], value: f32) {
        let i = coord[0] - self.origin[0];
        let j = coord[1] - self.origin[1];
        let k = coord[2] - self.origin[2];
        if i < 0
            || j < 0
            || k < 0
            || i as usize >= self.dims[0]
            || j as usize >= self.dims[1]
            || k as usize >= self.dims[2]
        {
            return;
        }
        let index = i as usize
            + j as usize * self.dims[0]
            + k as usize * self.dims[0] * self.dims[1];
        self.data[index] = value;
    }

    fn get(&self, coord: [i32; 3]) -> f32 {
        let i = coord[0] - self.origin[0];
        let j = coord[1] - self.origin[1];
        let k = coord[2] - self.origin[2];
        if i < 0
            || j < 0
            || k < 0
            || i as usize >= self.dims[0]
            || j as usize >= self.dims[1]
            || k as usize >= self.dims[2]
        {
            return 0.0;
        }
        self.data[i as usize
            + j as usize * self.dims[0]
            + k as usize * self.dims[0] * self.dims[1]]
    }
}

const MAX_DENSE_VOXELS: usize = 8_000_000;

/// Density value treated as opaque-scale by the original campfire reference.
///
/// Embergen writes half-float grids with wildly different units: the bundled
/// campfire peaks near 0.003, while an explosion peaks near 1.0. Applying a
/// single `Density Scale` to the raw numbers made one frame invisible and the
/// next one a saturated grey block. Both render backends now bring a grid's
/// peak back to this reference before applying the artist's scale.
pub const REFERENCE_DENSITY_PEAK: f32 = 0.003;

/// Multiplier that maps a grid's peak density to [`REFERENCE_DENSITY_PEAK`].
pub fn density_unit(peak: f32) -> f32 {
    if peak.is_finite() && peak > 1.0e-8 {
        REFERENCE_DENSITY_PEAK / peak
    } else {
        1.0
    }
}

impl VolumeGrid {
    pub fn sampler(&self) -> VolumeSampler {
        // Embergen's empty BLOSC frames can carry sentinel bboxes. Do not let
        // the inverted range wrap into a gigantic dense allocation.
        if self.bbox_min.iter().zip(self.bbox_max.iter()).any(|(min, max)| min > max)
            || self.voxel_count <= 0
        {
            return VolumeSampler {
                min: [i32::MAX; 3],
                max: [i32::MIN; 3],
                translation: [self.transform.translation[0] as f32; 3],
                voxel_size: [0.0; 3],
                dense: None,
                sparse: HashMap::new(),
                tiles: Vec::new(),
            };
        }
        let dims = [
            (self.bbox_max[0] - self.bbox_min[0] + 1).max(1) as usize,
            (self.bbox_max[1] - self.bbox_min[1] + 1).max(1) as usize,
            (self.bbox_max[2] - self.bbox_min[2] + 1).max(1) as usize,
        ];
        let voxels = dims[0].saturating_mul(dims[1]).saturating_mul(dims[2]);
        let mut sampler = VolumeSampler {
            min: self.bbox_min,
            max: self.bbox_max,
            translation: [
                self.transform.translation[0] as f32,
                self.transform.translation[1] as f32,
                self.transform.translation[2] as f32,
            ],
            voxel_size: [
                self.transform.voxel_size[0] as f32,
                self.transform.voxel_size[1] as f32,
                self.transform.voxel_size[2] as f32,
            ],
            dense: if dims.iter().all(|d| *d > 0) && voxels <= MAX_DENSE_VOXELS {
                Some(Dense {
                    data: vec![0.0; voxels],
                    dims,
                    origin: self.bbox_min,
                })
            } else {
                None
            },
            sparse: HashMap::new(),
            tiles: Vec::new(),
        };
        for sample in &self.values {
            if sample.scale >= 8.0 {
                if let Some(dense) = sampler.dense.as_mut() {
                    for z in 0..8 {
                        for y in 0..8 {
                            for x in 0..8 {
                                dense.set(
                                    [
                                        sample.coord[0] + x,
                                        sample.coord[1] + y,
                                        sample.coord[2] + z,
                                    ],
                                    sample.value,
                                );
                            }
                        }
                    }
                } else {
                    sampler.tiles.push((sample.coord, sample.value));
                }
            } else if let Some(dense) = sampler.dense.as_mut() {
                dense.set(sample.coord, sample.value);
            } else {
                sampler.sparse.insert(sample.coord, sample.value);
            }
        }
        sampler
    }
}

impl VolumeSampler {
    fn nearest(&self, coord: [i32; 3]) -> f32 {
        for axis in 0..3 {
            if coord[axis] < self.min[axis] || coord[axis] > self.max[axis] {
                return 0.0;
            }
        }
        if let Some(dense) = &self.dense {
            return dense.get(coord);
        }
        for (origin, value) in &self.tiles {
            if (origin[0]..origin[0] + 8).contains(&coord[0])
                && (origin[1]..origin[1] + 8).contains(&coord[1])
                && (origin[2]..origin[2] + 8).contains(&coord[2])
            {
                return *value;
            }
        }
        self.sparse.get(&coord).copied().unwrap_or(0.0)
    }

    /// Trilinear sample in grid-index coordinates.
    pub fn sample(&self, point: [f32; 3]) -> f32 {
        let base = [
            point[0].floor() as i32,
            point[1].floor() as i32,
            point[2].floor() as i32,
        ];
        let w = [
            point[0] - base[0] as f32,
            point[1] - base[1] as f32,
            point[2] - base[2] as f32,
        ];
        let mut total = 0.0;
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let weight = (if x == 0 { 1.0 - w[0] } else { w[0] })
                        * (if y == 0 { 1.0 - w[1] } else { w[1] })
                        * (if z == 0 { 1.0 - w[2] } else { w[2] });
                    if weight == 0.0 {
                        continue;
                    }
                    total += weight
                        * self.nearest([base[0] + x, base[1] + y, base[2] + z]);
                }
            }
        }
        total
    }

    fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let mut lo = [0.0; 3];
        let mut hi = [0.0; 3];
        for axis in 0..3 {
            lo[axis] = self.min[axis] as f32 - 0.5;
            hi[axis] = self.max[axis] as f32 + 0.5;
        }
        (lo, hi)
    }

    fn world_to_grid(&self, world: Vec3, parent_inverse: &Mat4) -> [f32; 3] {
        let local = parent_inverse.transform_point(world);
        let mut out = [0.0; 3];
        for axis in 0..3 {
            let value = match axis {
                0 => local.x,
                1 => local.y,
                _ => local.z,
            };
            let size = if self.voxel_size[axis].abs() > 1e-6 {
                self.voxel_size[axis]
            } else {
                1.0
            };
            out[axis] = (value - self.translation[axis]) / size;
        }
        out
    }

    fn direction_to_grid(&self, world: Vec3, parent_inverse: &Mat4) -> [f32; 3] {
        let local = parent_inverse.transform_vector(world);
        let mut out = [0.0; 3];
        for axis in 0..3 {
            let value = match axis {
                0 => local.x,
                1 => local.y,
                _ => local.z,
            };
            let size = if self.voxel_size[axis].abs() > 1e-6 {
                self.voxel_size[axis]
            } else {
                1.0
            };
            out[axis] = value / size;
        }
        out
    }
}

/// CPU sampling structure over one sparse three-component grid (for example
/// `velocity`). Small grids expand to a dense box, larger ones keep a hash of
/// leaf voxels and a list of active 8³ tiles, mirroring [`VolumeSampler`].
pub struct VectorSampler {
    min: [i32; 3],
    max: [i32; 3],
    voxel_size: [f32; 3],
    dense: Option<Vec<[f32; 3]>>,
    dims: [usize; 3],
    origin: [i32; 3],
    sparse: HashMap<[i32; 3], [f32; 3]>,
    tiles: Vec<([i32; 3], [f32; 3])>,
}

impl VectorSampler {
    fn index(&self, coord: [i32; 3]) -> Option<usize> {
        vector_index(self.dims, self.origin, coord)
    }

    fn nearest(&self, coord: [i32; 3]) -> [f32; 3] {
        for axis in 0..3 {
            if coord[axis] < self.min[axis] || coord[axis] > self.max[axis] {
                return [0.0; 3];
            }
        }
        if let Some(dense) = &self.dense {
            return self.index(coord).map_or([0.0; 3], |i| dense[i]);
        }
        for (origin, value) in &self.tiles {
            if (origin[0]..origin[0] + 8).contains(&coord[0])
                && (origin[1]..origin[1] + 8).contains(&coord[1])
                && (origin[2]..origin[2] + 8).contains(&coord[2])
            {
                return *value;
            }
        }
        self.sparse.get(&coord).copied().unwrap_or([0.0; 3])
    }

    /// Trilinear sample in grid-index coordinates.
    pub fn sample(&self, point: [f32; 3]) -> [f32; 3] {
        let base = [
            point[0].floor() as i32,
            point[1].floor() as i32,
            point[2].floor() as i32,
        ];
        let w = [
            point[0] - base[0] as f32,
            point[1] - base[1] as f32,
            point[2] - base[2] as f32,
        ];
        let mut total = [0.0f32; 3];
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let weight = (if x == 0 { 1.0 - w[0] } else { w[0] })
                        * (if y == 0 { 1.0 - w[1] } else { w[1] })
                        * (if z == 0 { 1.0 - w[2] } else { w[2] });
                    if weight == 0.0 {
                        continue;
                    }
                    let v = self.nearest([base[0] + x, base[1] + y, base[2] + z]);
                    for channel in 0..3 {
                        total[channel] += weight * v[channel];
                    }
                }
            }
        }
        total
    }

    /// Grid-index displacement for a world-space velocity over a shutter of
    /// one unit: world velocity divided by the grid's voxel size.
    pub fn grid_displacement(&self, velocity: [f32; 3]) -> [f32; 3] {
        let mut out = [0.0f32; 3];
        for axis in 0..3 {
            let size = if self.voxel_size[axis].abs() > 1e-6 {
                self.voxel_size[axis]
            } else {
                1.0
            };
            out[axis] = velocity[axis] / size;
        }
        out
    }
}

impl VolumeGrid {
    /// Build a sampler for a decoded vector grid. Returns `None` for scalar
    /// grids or degenerate bounds.
    pub fn vector_sampler(&self) -> Option<VectorSampler> {
        if self.vectors.is_empty() {
            return None;
        }
        if self.bbox_min.iter().zip(self.bbox_max.iter()).any(|(min, max)| min > max) {
            return None;
        }
        let dims = [
            (self.bbox_max[0] - self.bbox_min[0] + 1).max(1) as usize,
            (self.bbox_max[1] - self.bbox_min[1] + 1).max(1) as usize,
            (self.bbox_max[2] - self.bbox_min[2] + 1).max(1) as usize,
        ];
        let voxels = dims[0].saturating_mul(dims[1]).saturating_mul(dims[2]);
        let dense = if voxels <= MAX_DENSE_VOXELS {
            Some(vec![[0.0f32; 3]; voxels])
        } else {
            None
        };
        let mut sampler = VectorSampler {
            min: self.bbox_min,
            max: self.bbox_max,
            voxel_size: [
                self.transform.voxel_size[0] as f32,
                self.transform.voxel_size[1] as f32,
                self.transform.voxel_size[2] as f32,
            ],
            dense,
            dims,
            origin: self.bbox_min,
            sparse: HashMap::new(),
            tiles: Vec::new(),
        };
        for sample in &self.vectors {
            if sample.scale >= 8.0 {
                if let Some(dense) = sampler.dense.as_mut() {
                    for z in 0..8 {
                        for y in 0..8 {
                            for x in 0..8 {
                                if let Some(i) = vector_index(
                                    sampler.dims,
                                    sampler.origin,
                                    [
                                        sample.coord[0] + x,
                                        sample.coord[1] + y,
                                        sample.coord[2] + z,
                                    ],
                                ) {
                                    dense[i] = sample.value;
                                }
                            }
                        }
                    }
                } else {
                    sampler.tiles.push((sample.coord, sample.value));
                }
            } else if let Some(dense) = sampler.dense.as_mut() {
                if let Some(i) = vector_index(sampler.dims, sampler.origin, sample.coord) {
                    dense[i] = sample.value;
                }
            } else {
                sampler.sparse.insert(sample.coord, sample.value);
            }
        }
        Some(sampler)
    }
}

/// Dense index of a grid coordinate inside the active bounds, `None` outside.
fn vector_index(dims: [usize; 3], origin: [i32; 3], coord: [i32; 3]) -> Option<usize> {
    let i = coord[0] - origin[0];
    let j = coord[1] - origin[1];
    let k = coord[2] - origin[2];
    if i < 0
        || j < 0
        || k < 0
        || i as usize >= dims[0]
        || j as usize >= dims[1]
        || k as usize >= dims[2]
    {
        return None;
    }
    Some(i as usize + j as usize * dims[0] + k as usize * dims[0] * dims[1])
}

/// How the volume's colour is derived from its grids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmissionMode {
    /// Fixed smoke/fire tint driven by the emission grid. The legacy look.
    Heat = 0,
    /// Planckian colour from a temperature grid in kelvin.
    Blackbody = 1,
    /// Colour from three scalar grids, modulated by the emission grid.
    RgbGrids = 2,
}

impl EmissionMode {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Blackbody,
            2 => Self::RgbGrids,
            _ => Self::Heat,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum DensityNormalization {
    #[default]
    PerFramePeak,
    FixedReference(f32),
    Raw,
}

impl DensityNormalization {
    pub fn from_params(mode: usize, reference: f32) -> Self {
        match mode {
            1 => Self::FixedReference(reference),
            2 => Self::Raw,
            _ => Self::PerFramePeak,
        }
    }

    pub fn unit(self, frame_peak: f32) -> f32 {
        match self {
            Self::PerFramePeak => density_unit(frame_peak),
            Self::FixedReference(peak) => density_unit(peak),
            Self::Raw => 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VolumeQuality {
    #[default]
    Manual,
    Draft,
    Final,
}

impl VolumeQuality {
    pub fn from_index(index: usize) -> Self {
        match index { 1 => Self::Draft, 2 => Self::Final, _ => Self::Manual }
    }

    pub fn steps(self, manual: usize) -> usize {
        match self { Self::Manual => manual.clamp(1, 256), Self::Draft => 48, Self::Final => 256 }
    }

    fn ray_steps(self, base: usize, dir: [f32; 3], span: f32) -> usize {
        if self != Self::Final { return base; }
        let max_axis = dir.iter().fold(0.0f32, |a, d| a.max(d.abs()));
        base.max((span * max_axis * 2.0).ceil() as usize).min(1024)
    }
}

/// Preview isolation: show only one layer of the volume without changing its
/// stored look. `Off` is the normal full composite.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VolumeSolo {
    #[default]
    Off,
    Smoke,
    Fire,
    Alpha,
}

impl VolumeSolo {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Smoke,
            2 => Self::Fire,
            3 => Self::Alpha,
            _ => Self::Off,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

/// Fixed-function look used by the CPU reference raymarch and shared with the
/// GPU path. Grid names are carried here so both backends resolve the same
/// fields from a frame.
#[derive(Clone, Debug)]
pub struct VolumeShading {
    pub density_scale: f32,
    pub density_mode: DensityNormalization,
    pub quality: VolumeQuality,
    /// Fit is a unit conversion, not an opacity adjustment.
    pub optical_distance_scale: f32,
    /// Values at or below this threshold contribute no opacity.
    pub density_threshold: f32,
    /// Gamma applied to the scaled optical density before absorption.
    pub density_gamma: f32,
    pub steps: usize,
    pub smoke: [f32; 3],
    pub fire: [f32; 3],
    pub emission_mode: EmissionMode,
    /// Emission grid scaled by `emission_gain` to reach 0..1 in Heat mode.
    pub emission_gain: f32,
    /// Multiplier on fire radiance only: brightens fire without changing the
    /// smoke tint or the density-driven alpha.
    pub fire_intensity: f32,
    /// Temperature grid read by `EmissionMode::Blackbody`.
    pub temperature_grid: String,
    /// Multiplier converting temperature grid units to kelvin.
    pub temperature_scale: f32,
    /// Red, green and blue grids used by `EmissionMode::RgbGrids`.
    pub rgb_grids: [String; 3],
    /// Preview isolation; never alters the saved smoke/fire colours.
    pub solo: VolumeSolo,
    /// Response to scene lights and HDRI, `0` keeps the legacy unlit smoke
    /// tint. When the scene has no light the unlit tint is kept regardless.
    pub lighting: f32,
    /// Strength of density self-shadowing along each light ray, `0` disables
    /// it. Emission is never darkened; only the lit smoke term is affected.
    pub self_shadow: f32,
    /// Henyey-Greenstein anisotropy, `0` keeps the isotropic camera-facing
    /// response. Positive values scatter forward, so backlit smoke glows.
    pub anisotropy: f32,
    /// Multiple-scattering approximation weight, `0` disables it. Blends a
    /// softer second lobe with a square-root transmittance so thick smoke is
    /// less dark in shadow than pure single scattering predicts.
    pub multi_scatter: f32,
    /// Vector grid used for velocity streaks; empty auto-selects the first
    /// decoded vector grid whose name contains "vel", else the first one.
    pub vector_grid: String,
    /// Shutter length for advecting the density along the vector grid. `0`
    /// keeps the legacy unblurred density sample.
    pub velocity_streaks: f32,
}

impl Default for VolumeShading {
    fn default() -> Self {
        Self {
            density_scale: 55.0,
            density_mode: DensityNormalization::PerFramePeak,
            quality: VolumeQuality::Manual,
            optical_distance_scale: 1.0,
            density_threshold: 0.0,
            density_gamma: 1.0,
            steps: 96,
            smoke: [0.18, 0.20, 0.24],
            fire: [1.0, 0.42, 0.09],
            emission_mode: EmissionMode::Heat,
            emission_gain: 2.0,
            fire_intensity: 1.0,
            temperature_grid: "temperature".to_string(),
            temperature_scale: 1.0,
            rgb_grids: [String::new(), String::new(), String::new()],
            solo: VolumeSolo::Off,
            lighting: 1.0,
            self_shadow: 1.0,
            anisotropy: 0.0,
            multi_scatter: 0.0,
            vector_grid: String::new(),
            velocity_streaks: 0.0,
        }
    }
}

/// Scene lighting inputs shared with the CPU rasteriser.
///
/// The volume has no surface normal of its own, so each sample is shaded as a
/// small isotropic scatterer facing the camera: the light direction is taken
/// against the reverse view ray. Punctual lights are attenuated by mesh
/// occluders (when they cast shadows) and by the volume's own density; HDRI
/// lights contribute their preintegrated irradiance.
pub(crate) struct VolumeLightContext<'a> {
    pub lights: &'a [CompiledLight],
    pub occluders: &'a [Occluder],
    /// Node id of the volume; never matches a mesh occluder, so every mesh can
    /// shadow the volume even when a light only self-shadows its own mesh.
    pub receiver: NodeId,
}

/// Number of density samples along each light ray used for self-shadowing.
/// Kept fixed so CPU and GPU agree and the cost stays bounded; twelve steps
/// resolve the shadow gradient inside thick plumes better than six.
pub(crate) const SELF_SHADOW_STEPS: usize = 12;

/// Henyey-Greenstein phase function normalised to `1` at `g = 0`, so the
/// isotropic default reproduces the legacy response exactly. `cos_theta` is
/// the angle between the incoming light propagation and the direction towards
/// the camera.
fn hg_phase(g: f32, cos_theta: f32) -> f32 {
    let g = g.clamp(-0.9, 0.9);
    let g2 = g * g;
    let denom = (1.0 + g2 - 2.0 * g * cos_theta).max(1.0e-4);
    (1.0 - g2) / denom.powf(1.5)
}

/// Transmittance from a volume sample towards a light, through the density
/// grid itself. Emission is self-lit and does not use this term.
fn self_shadow_transmittance(
    shading: &VolumeShading,
    density: &VolumeSampler,
    density_unit: f32,
    parent_inverse: &Mat4,
    lo: [f32; 3],
    hi: [f32; 3],
    point: [f32; 3],
    world_direction: Vec3,
    max_distance: f32,
) -> f32 {
    let dir = density.direction_to_grid(world_direction, parent_inverse);
    let Some((near, far)) = ray_box(lo, hi, point, dir) else {
        return 1.0;
    };
    let start = near.max(1.0e-4);
    let end = if max_distance.is_finite() { far.min(max_distance) } else { far };
    if end <= start {
        return 1.0;
    }
    let dt = (end - start) / SELF_SHADOW_STEPS as f32;
    let density_scale = shading.density_scale.max(0.0);
    let gamma = shading.density_gamma.max(0.01);
    let mut tau = 0.0f32;
    for step in 0..SELF_SHADOW_STEPS {
        let t = start + (step as f32 + 0.5) * dt;
        let p = [
            point[0] + dir[0] * t,
            point[1] + dir[1] * t,
            point[2] + dir[2] * t,
        ];
        let raw = density.sample(p).max(0.0) * density_unit;
        let d = ((raw - shading.density_threshold).max(0.0) * density_scale).powf(gamma);
        tau += d * dt * shading.optical_distance_scale.max(0.0);
    }
    (-tau * shading.self_shadow).exp()
}

/// Scene-light response of one volume sample: the linear RGB multiplier
/// applied to the smoke albedo. `[1, 1, 1]` means the legacy unlit look, which
/// is also returned when the scene has no usable light.
#[allow(clippy::too_many_arguments)]
fn scene_light_response(
    shading: &VolumeShading,
    context: Option<&VolumeLightContext<'_>>,
    density: &VolumeSampler,
    density_unit: f32,
    parent_inverse: &Mat4,
    lo: [f32; 3],
    hi: [f32; 3],
    point: [f32; 3],
    world: Vec3,
    normal: Vec3,
    px: u32,
    py: u32,
) -> [f32; 3] {
    let Some(ctx) = context else {
        return [1.0; 3];
    };
    if shading.lighting <= 0.0 || ctx.lights.is_empty() {
        return [1.0; 3];
    }
    let mut lit = [0.0f32; 3];
    let mut has_light = false;
    let anisotropy = shading.anisotropy.clamp(-0.9, 0.9);
    let multi = shading.multi_scatter.clamp(0.0, 1.0);
    for light in ctx.lights.iter().take(16) {
        if light.intensity <= 0.0 {
            continue;
        }
        if light.kind == LightKind::Hdri {
            let Some(map) = light.hdri_map.as_ref() else {
                continue;
            };
            let irradiance = map.diffuse(normal, light.hdri_rotation, light.hdri_samples);
            // HDRI light arrives from every direction; approximate the smoke's
            // own occlusion with the transmittance towards world up, scaled by
            // Self Shadow. At 0 the irradiance is applied unoccluded.
            let mut transmittance = 1.0;
            if shading.self_shadow > 0.0 {
                let up = self_shadow_transmittance(
                    shading,
                    density,
                    density_unit,
                    parent_inverse,
                    lo,
                    hi,
                    point,
                    Vec3::Y,
                    f32::INFINITY,
                );
                transmittance = 1.0 - shading.self_shadow + shading.self_shadow * up;
            }
            for channel in 0..3 {
                lit[channel] += light.colour[channel]
                    * light.intensity
                    * irradiance[channel].max(0.0)
                    * transmittance;
            }
            has_light = true;
            continue;
        }
        let samples = light_samples(light, world, normal);
        if samples.is_empty() {
            continue;
        }
        has_light = true;
        for sample in samples {
            let dot = sample.direction.dot(normal);
            let ndotl = if light.kind == LightKind::Ambient {
                1.0
            } else {
                dot.max(0.0)
            };
            // Isotropic (g = 0) keeps the legacy camera-facing gate. With
            // anisotropy the response blends towards a Henyey-Greenstein lobe,
            // so backlit smoke glows through forward scattering.
            let mut angular = ndotl;
            let mut soft = 1.0;
            if light.kind != LightKind::Ambient && anisotropy != 0.0 {
                let cos_scatter = -dot;
                let weight = anisotropy.abs();
                let phase = hg_phase(anisotropy, cos_scatter);
                angular = ndotl + weight * (phase - ndotl);
                soft = hg_phase(-0.5 * anisotropy, cos_scatter);
            }
            if light.kind != LightKind::Ambient && angular <= 0.0 {
                continue;
            }
            let mut visibility = 1.0;
            if light.cast_shadow && light.kind != LightKind::Ambient && !ctx.occluders.is_empty() {
                visibility = shadow_visibility(
                    light,
                    &sample,
                    world,
                    normal,
                    ctx.receiver,
                    ctx.occluders,
                    px,
                    py,
                );
            }
            if visibility <= 0.0 {
                continue;
            }
            let mut transmittance = 1.0;
            if shading.self_shadow > 0.0 && light.cast_shadow && light.kind != LightKind::Ambient {
                transmittance = self_shadow_transmittance(
                    shading,
                    density,
                    density_unit,
                    parent_inverse,
                    lo,
                    hi,
                    point,
                    sample.direction,
                    sample.distance,
                );
            }
            // Multiple scattering: blend the single-scatter lobe with a softer
            // counter-lobe whose shadow uses sqrt(T), which keeps thick smoke
            // from collapsing to black on the far side.
            let weight = if light.kind == LightKind::Ambient {
                1.0
            } else if multi > 0.0 {
                (1.0 - multi) * angular * transmittance + multi * soft * transmittance.sqrt()
            } else {
                angular * transmittance
            };
            let gain = visibility * weight;
            for channel in 0..3 {
                lit[channel] += sample.colour[channel] * gain;
            }
        }
    }
    if !has_light {
        return [1.0; 3];
    }
    [
        lit[0] * shading.lighting,
        lit[1] * shading.lighting,
        lit[2] * shading.lighting,
    ]
}

/// Approximate Planckian locus colour for a temperature in kelvin.
///
/// The fit is the standard piecewise approximation valid from 1000 K to
/// 40 000 K. Values are normalised to 0..1 in scene-linear style, matching
/// the artist-facing smoke/fire colours used by the fixed Heat mode.
pub fn blackbody_rgb(kelvin: f32) -> [f32; 3] {
    let t = kelvin.clamp(1000.0, 40_000.0) / 100.0;
    let (r, g, b) = if t <= 66.0 {
        let g = 99.470_802_586_1 * t.ln() - 161.119_568_166_1;
        let b = if t <= 19.0 {
            0.0
        } else {
            138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
        };
        (255.0, g, b)
    } else {
        let r = 329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2);
        let g = 288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2);
        (r, g, 255.0)
    };
    [
        (r / 255.0).clamp(0.0, 1.0),
        (g / 255.0).clamp(0.0, 1.0),
        (b / 255.0).clamp(0.0, 1.0),
    ]
}

pub(crate) fn ray_box(lo: [f32; 3], hi: [f32; 3], origin: [f32; 3], dir: [f32; 3]) -> Option<(f32, f32)> {
    let mut near = f32::NEG_INFINITY;
    let mut far = f32::INFINITY;
    for axis in 0..3 {
        if dir[axis].abs() < 1e-8 {
            if origin[axis] < lo[axis] || origin[axis] > hi[axis] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / dir[axis];
        let mut a = (lo[axis] - origin[axis]) * inv;
        let mut b = (hi[axis] - origin[axis]) * inv;
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        near = near.max(a);
        far = far.min(b);
        if near > far {
            return None;
        }
    }
    let near = near.max(0.0);
    (near <= far).then_some((near, far))
}

fn lerp_colour(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Raymarch one volume into scene-linear premultiplied RGBA. Every step is a
/// pure function of the ray and the immutable frame, so scrubbing reproduces
/// exactly the same image without a simulation cache.
pub fn raymarch(
    camera: &Camera,
    frame: &VolumeFrame,
    density_name: &str,
    emission_name: Option<&str>,
    parent: &Mat4,
    width: usize,
    height: usize,
    shading: &VolumeShading,
) -> crate::engine::Image {
    raymarch_lit(camera, frame, density_name, emission_name, parent, width, height, shading, None, None)
}

/// Per-pixel deep samples emitted by one volume raymarch. Every entry is a
/// `(camera distance, premultiplied RGBA)` pair in front-to-back order, so the
/// scene compositor can interleave volume and geometry samples by true depth.
#[derive(Clone, Debug, Default)]
pub(crate) struct VolumeDeepSamples {
    pub pixels: Vec<Vec<(f32, [f32; 4])>>,
}

/// Same raymarch with optional scene lighting and opaque-geometry occlusion.
///
/// `occlusion` holds one distance per output pixel, measured from the camera
/// along the pixel ray to the nearest opaque surface (`INFINITY` when nothing
/// occludes it). Rays stop there, so a card in front hides the volume, a card
/// behind leaves it untouched, and a card crossing the plume cuts it at the
/// surface. `lighting` supplies the scene lights and mesh occluders used for
/// the smoke term; fire emission stays self-lit.
#[allow(clippy::too_many_arguments)]
pub(crate) fn raymarch_lit(
    camera: &Camera,
    frame: &VolumeFrame,
    density_name: &str,
    emission_name: Option<&str>,
    parent: &Mat4,
    width: usize,
    height: usize,
    shading: &VolumeShading,
    lighting: Option<&VolumeLightContext<'_>>,
    occlusion: Option<&[f32]>,
) -> crate::engine::Image {
    raymarch_impl(
        camera, frame, density_name, emission_name, parent, width, height, shading, lighting,
        occlusion, false,
    )
    .0
}

/// Same raymarch, also collecting one deep sample per non-negligible density
/// step. Each sample's `z` is the distance from the camera eye to the centre
/// of the step in world units, matching `RasterBase::opaque` and the OpenEXR
/// deep `Z` convention (smaller is nearer).
#[allow(clippy::too_many_arguments)]
pub(crate) fn raymarch_lit_deep(
    camera: &Camera,
    frame: &VolumeFrame,
    density_name: &str,
    emission_name: Option<&str>,
    parent: &Mat4,
    width: usize,
    height: usize,
    shading: &VolumeShading,
    lighting: Option<&VolumeLightContext<'_>>,
    occlusion: Option<&[f32]>,
) -> (crate::engine::Image, VolumeDeepSamples) {
    let (image, samples) = raymarch_impl(
        camera, frame, density_name, emission_name, parent, width, height, shading, lighting,
        occlusion, true,
    );
    (image, samples.unwrap_or_default())
}

#[allow(clippy::too_many_arguments)]
fn raymarch_impl(
    camera: &Camera,
    frame: &VolumeFrame,
    density_name: &str,
    emission_name: Option<&str>,
    parent: &Mat4,
    width: usize,
    height: usize,
    shading: &VolumeShading,
    lighting: Option<&VolumeLightContext<'_>>,
    occlusion: Option<&[f32]>,
    collect_deep: bool,
) -> (crate::engine::Image, Option<VolumeDeepSamples>) {
    let mut out = crate::engine::Image::new(width.max(1), height.max(1));
    if width == 0 || height == 0 || shading.steps == 0 {
        return (out, None);
    }
    let Some(density_grid) = frame.grid(density_name) else {
        return (out, None);
    };
    if density_grid.values.is_empty() { return (out, None); }
    let mut deep_pixels = collect_deep.then(|| vec![vec![Vec::new(); width]; height.max(1)]);
    let density_unit = shading.density_mode.unit(density_grid.min_max().map_or(0.0, |(_, peak)| peak));
    let density = density_grid.sampler();
    let emission = emission_name
        .and_then(|name| frame.grid(name))
        .map(VolumeGrid::sampler);
    let temperature = if shading.emission_mode == EmissionMode::Blackbody {
        frame.grid(&shading.temperature_grid).map(VolumeGrid::sampler)
    } else {
        None
    };
    let rgb: Vec<Option<VolumeSampler>> = if shading.emission_mode == EmissionMode::RgbGrids {
        shading
            .rgb_grids
            .iter()
            .map(|name| frame.grid(name).map(VolumeGrid::sampler))
            .collect()
    } else {
        vec![None, None, None]
    };
    let rgb_ready = rgb.iter().all(Option::is_some);
    // Optional vector field for velocity streaks: advect the density sample
    // backwards along the flow over a shutter so fast plumes smear instead of
    // rendering as a crisp frozen frame.
    let velocity = if shading.velocity_streaks > 0.0 {
        let named = frame.grid(&shading.vector_grid).filter(|grid| grid.is_vector());
        named
            .or_else(|| {
                frame
                    .grids
                    .iter()
                    .filter(|grid| grid.is_vector())
                    .find(|grid| grid.name.to_ascii_lowercase().contains("vel"))
            })
            .or_else(|| frame.grids.iter().find(|grid| grid.is_vector()))
            .and_then(VolumeGrid::vector_sampler)
    } else {
        None
    };
    let velocity_shutter = shading.velocity_streaks.max(0.0);
    let aspect = width as f32 / height as f32;
    let inverse_view_projection = camera.view_projection(aspect).inverse();
    let parent_inverse = parent.inverse();
    let (lo, hi) = density.bounds();
    let base_steps = shading.quality.steps(shading.steps);
    let density_scale = shading.density_scale.max(0.0);
    let eye = camera.position();
    let shade_with_lights = lighting.is_some_and(|ctx| {
        shading.lighting > 0.0 && !ctx.lights.is_empty()
    });

    let march = |y: usize, row: &mut [[f32; 4]], mut deep_row: Option<&mut [Vec<(f32, [f32; 4])>]>| {
        for (x, pixel) in row.iter_mut().enumerate() {
            let ndc_x = (x as f32 + 0.5) / width as f32 * 2.0 - 1.0;
            let ndc_y = 1.0 - (y as f32 + 0.5) / height as f32 * 2.0;
            let unproject = |z: f32| {
                inverse_view_projection
                    .transform_homogeneous(Vec4::new(ndc_x, ndc_y, z, 1.0))
                    .to_cartesian()
                    .unwrap_or(Vec3::ZERO)
            };
            let near = unproject(-1.0);
            let far = unproject(1.0);
            let direction = (far - near).normalized();
            if direction.length_squared() < 1e-8 {
                continue;
            }
            let origin = density.world_to_grid(near, &parent_inverse);
            let dir = density.direction_to_grid(direction, &parent_inverse);
            let Some((start, mut end)) = ray_box(lo, hi, origin, dir) else {
                continue;
            };
            let near_distance = (near - eye).length();
            if let Some(depth) = occlusion {
                let surface = depth.get(y * width + x).copied().unwrap_or(f32::INFINITY);
                if surface.is_finite() {
                    end = end.min(surface - near_distance);
                }
            }
            if end <= start {
                continue;
            }
            let steps = shading.quality.ray_steps(base_steps, dir, end - start);
            let dt = (end - start) / steps as f32;
            let mut alpha = 0.0f32;
            let mut colour = [0.0f32; 3];
            let mut t = start;
            for _ in 0..steps {
                let point = [
                    origin[0] + dir[0] * (t + 0.5 * dt),
                    origin[1] + dir[1] * (t + 0.5 * dt),
                    origin[2] + dir[2] * (t + 0.5 * dt),
                ];
                let raw = if let Some(field) = &velocity {
                    // Three-tap temporal blur along the flow: sample the
                    // density at the current point and at two points advected
                    // backwards by half and full shutter.
                    let step = field.grid_displacement(field.sample(point));
                    let mut sum = 0.0f32;
                    for tap in 0..3 {
                        let back = velocity_shutter * tap as f32 * 0.5;
                        sum += density
                            .sample([
                                point[0] - step[0] * back,
                                point[1] - step[1] * back,
                                point[2] - step[2] * back,
                            ])
                            .max(0.0);
                    }
                    (sum / 3.0) * density_unit
                } else {
                    density.sample(point).max(0.0) * density_unit
                };
                let d = ((raw - shading.density_threshold).max(0.0) * density_scale)
                    .powf(shading.density_gamma.max(0.01));
                if d > 1e-5 {
                    let a = 1.0 - (-d * (dt * shading.optical_distance_scale)).exp();
                    let heat = emission
                        .as_ref()
                        .map(|grid| (grid.sample(point).max(0.0) * shading.emission_gain).clamp(0.0, 1.0));
                    let fire_scale = shading.fire_intensity.max(0.0);
                    let fire_tint = [
                        shading.fire[0] * fire_scale,
                        shading.fire[1] * fire_scale,
                        shading.fire[2] * fire_scale,
                    ];
                    // Scene-light multiplier for the smoke albedo. Emission
                    // (fire, blackbody, RGB radiance) is self-lit and never
                    // multiplied by this term.
                    let smoke_lit = if shade_with_lights {
                        let light_world = near + direction * (t + 0.5 * dt);
                        let normal = Vec3::new(-direction.x, -direction.y, -direction.z);
                        let response = scene_light_response(
                            shading,
                            lighting,
                            &density,
                            density_unit,
                            &parent_inverse,
                            lo,
                            hi,
                            point,
                            light_world,
                            normal,
                            x as u32,
                            y as u32,
                        );
                        [
                            shading.smoke[0] * response[0],
                            shading.smoke[1] * response[1],
                            shading.smoke[2] * response[2],
                        ]
                    } else {
                        shading.smoke
                    };
                    // Full composite, emission-only radiance and the fire mask
                    // are computed together so Solo previews never alter the
                    // stored colours or the density-driven alpha.
                    let (shade, fire_only, fire_mask) = match shading.emission_mode {
                        EmissionMode::Heat => {
                            let h = heat.unwrap_or(0.0);
                            (
                                lerp_colour(smoke_lit, fire_tint, h),
                                lerp_colour([0.0; 3], fire_tint, h),
                                h,
                            )
                        }
                        EmissionMode::Blackbody => match &temperature {
                            Some(grid) => {
                                let kelvin = grid.sample(point).max(0.0) * shading.temperature_scale;
                                if kelvin >= 1000.0 {
                                    let rgb = blackbody_rgb(kelvin);
                                    let gain = shading.emission_gain.max(0.0) * fire_scale;
                                    let radiance = [rgb[0] * gain, rgb[1] * gain, rgb[2] * gain];
                                    (radiance, radiance, 1.0)
                                } else {
                                    let h = heat.unwrap_or(0.0);
                                    (
                                        lerp_colour(smoke_lit, fire_tint, h),
                                        lerp_colour([0.0; 3], fire_tint, h),
                                        h,
                                    )
                                }
                            }
                            None => {
                                let h = heat.unwrap_or(0.0);
                                (
                                    lerp_colour(smoke_lit, fire_tint, h),
                                    lerp_colour([0.0; 3], fire_tint, h),
                                    h,
                                )
                            }
                        },
                        EmissionMode::RgbGrids => {
                            if rgb_ready {
                                let intensity = heat.unwrap_or(1.0);
                                let radiance = [
                                    rgb[0].as_ref().map_or(0.0, |g| g.sample(point).max(0.0).clamp(0.0, 1.0)) * intensity * fire_scale,
                                    rgb[1].as_ref().map_or(0.0, |g| g.sample(point).max(0.0).clamp(0.0, 1.0)) * intensity * fire_scale,
                                    rgb[2].as_ref().map_or(0.0, |g| g.sample(point).max(0.0).clamp(0.0, 1.0)) * intensity * fire_scale,
                                ];
                                (radiance, radiance, intensity)
                            } else {
                                let h = heat.unwrap_or(0.0);
                                (
                                    lerp_colour(smoke_lit, fire_tint, h),
                                    lerp_colour([0.0; 3], fire_tint, h),
                                    h,
                                )
                            }
                        }
                    };
                    let shade = match shading.solo {
                        VolumeSolo::Off => shade,
                        VolumeSolo::Smoke => smoke_lit,
                        VolumeSolo::Fire => fire_only,
                        VolumeSolo::Alpha => [1.0, 1.0, 1.0],
                    };
                    let solo_weight = if shading.solo == VolumeSolo::Fire {
                        fire_mask.clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let sample_alpha = a * solo_weight;
                    let contribution = (1.0 - alpha) * sample_alpha;
                    for channel in 0..3 {
                        colour[channel] += shade[channel] * contribution;
                    }
                    alpha += contribution;
                    if let Some(samples) = deep_row.as_deref_mut().map(|row| &mut row[x]) {
                        if sample_alpha > 1e-6 {
                            let z = near_distance + t + 0.5 * dt;
                            // `DeepFrame::flatten` applies front-to-back
                            // transmittance itself, so each sample carries the
                            // step's own opacity (not the transmittance-weighted
                            // `contribution`). Flattening these samples then
                            // reproduces the raymarch bit for bit.
                            samples.push((
                                z,
                                [
                                    shade[0] * sample_alpha,
                                    shade[1] * sample_alpha,
                                    shade[2] * sample_alpha,
                                    sample_alpha,
                                ],
                            ));
                        }
                    }
                    if alpha > 0.995 {
                        break;
                    }
                }
                t += dt;
            }
            *pixel = [colour[0], colour[1], colour[2], alpha.min(1.0)];
        }
    };
    if let Some(rows) = deep_pixels.as_mut() {
        out.px
            .par_chunks_mut(width)
            .zip(rows.par_iter_mut())
            .enumerate()
            .for_each(|(y, (row, deep_row))| march(y, row, Some(deep_row)));
        let pixels = deep_pixels
            .take()
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .collect();
        (out, Some(VolumeDeepSamples { pixels }))
    } else {
        out.px
            .par_chunks_mut(width)
            .enumerate()
            .for_each(|(y, row)| march(y, row, None));
        (out, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/vdb/smallCampfire_0000.vdb")
    }

    #[test]
    fn reads_a_real_embergen_frame() {
        let frame = load_frame(&fixture(), 0).unwrap();
        assert_eq!(frame.grids.len(), 2);
        let density = frame.grid("density").unwrap();
        assert!(density.sampled);
        // OpenVDB-rs reports the tree topology without the storage suffix;
        // half precision is preserved by the dedicated flag.
        assert_eq!(density.grid_type, "Tree_float_5_4_3");
        assert!(density.half_float);
        assert_eq!(density.bbox_min, [19, 21, 2]);
        assert_eq!(density.bbox_max, [125, 137, 172]);
        assert_eq!(density.voxel_count, 154_420);
        assert_eq!(density.active_voxels(), 154_420);
        assert_eq!(density.values.len(), 153_398);
        assert_eq!(density.transform.voxel_size, [1.0, 1.0, 1.0]);
        assert_eq!(density.transform.translation, [-79.5, 80.0, -159.5]);
        let (min, max) = density.min_max().unwrap();
        assert!((min - 0.0020008087).abs() < 1.0e-7);
        assert!((max - 0.0029983520).abs() < 1.0e-7);
        assert!(frame.grid("flames").unwrap().sampled);
    }

    #[test]
    fn cache_evicts_the_least_recent_frame_and_reuses_hits() {
        let path = fixture();
        let mut cache = VolumeCache::new(2);
        let first = cache.load(&path, 0).unwrap();
        cache.load(&path, 1).unwrap();
        assert!(Arc::ptr_eq(&first, &cache.get(&path, 0).unwrap()));
        cache.load(&path, 2).unwrap();
        assert!(cache.get(&path, 0).is_none());
        assert!(cache.get(&path, 1).is_some());
        assert_eq!(cache.len(), 2);
        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn frame_path_follows_the_file_sequence() {
        let path = frame_path("fire_####.vdb", true, 10, 20, 2, 5, 7);
        assert_eq!(path, "fire_0014.vdb");
        assert_eq!(frame_path("one.vdb", false, 0, 0, 1, 0, 4), "one.vdb");
        assert_eq!(frame_path("one_###.vdb", false, 0, 0, 1, 0, 4), "one_004.vdb");
    }

    #[test]
    fn grid_filter_accepts_star_and_case_insensitive_names() {
        assert!(wants_grid("*", "density"));
        assert!(wants_grid("", "flames"));
        assert!(wants_grid("density, temperature", "temperature"));
        assert!(wants_grid("DENSITY", "density"));
        assert!(!wants_grid("velocity", "density"));
    }

    #[test]
    fn sampler_interpolates_the_fixture_and_ignores_empty_space() {
        let frame = load_frame(&fixture(), 0).unwrap();
        let density = frame.grid("density").unwrap().sampler();
        assert!(
            (density.sample([19.0, 100.0, 111.0]) - 0.00207901).abs() < 1.0e-6
        );
        assert_eq!(density.sample([0.0, 0.0, 0.0]), 0.0);
    }

    fn synthetic_frame() -> VolumeFrame {
        let make = |name: &str, value: f32| {
            let mut values = Vec::new();
            for z in -8..=7 {
                for y in -8..=7 {
                    for x in -8..=7 {
                        values.push(VolumeVoxel {
                            coord: [x, y, z],
                            value,
                            scale: 1.0,
                        });
                    }
                }
            }
            VolumeGrid {
                name: name.to_string(),
                grid_type: "Tree_float_5_4_3".into(),
                bbox_min: [-8, -8, -8],
                bbox_max: [7, 7, 7],
                voxel_count: values.len() as i64,
                half_float: false,
                sampled: true,
                transform: VolumeTransform {
                    translation: [0.0; 3],
                    voxel_size: [1.0; 3],
                },
                values,
                vectors: Vec::new(),
            }
        };
        VolumeFrame {
            path: PathBuf::from("synthetic.vdb"),
            frame: 0,
            grids: vec![
                make("density", 0.5),
                make("flames", 0.5),
                make("temperature", 3000.0),
                make("red", 1.0),
                make("green", 0.0),
                make("blue", 0.0),
            ],
        }
    }

    #[test]
    fn blackbody_colour_warms_from_red_toward_white() {
        let cool = blackbody_rgb(1200.0);
        let warm = blackbody_rgb(3000.0);
        let white = blackbody_rgb(6500.0);
        assert!(cool[0] > 0.9 && cool[1] < 0.4 && cool[2] < 0.01, "{cool:?}");
        assert!(warm[2] > cool[2] && warm[1] > cool[1], "{warm:?}");
        assert!(white[2] > 0.9 && white[0] > 0.9, "{white:?}");
    }

    #[test]
    fn shading_modes_and_density_ramp_change_the_reference_render() {
        let frame = synthetic_frame();
        let camera = Camera::at(Vec3::new(0.0, 0.0, 30.0));
        let shoot = |shading: &VolumeShading| {
            raymarch(
                &camera,
                &frame,
                "density",
                Some("flames"),
                &Mat4::IDENTITY,
                32,
                32,
                shading,
            )
        };
        let base = shoot(&VolumeShading {
            steps: 16,
            ..VolumeShading::default()
        });
        let blackbody = shoot(&VolumeShading {
            steps: 16,
            emission_mode: EmissionMode::Blackbody,
            temperature_scale: 1.0,
            ..VolumeShading::default()
        });
        let rgb = shoot(&VolumeShading {
            steps: 16,
            emission_mode: EmissionMode::RgbGrids,
            rgb_grids: ["red".into(), "green".into(), "blue".into()],
            ..VolumeShading::default()
        });
        let thresholded = shoot(&VolumeShading {
            steps: 16,
            density_threshold: 0.6,
            ..VolumeShading::default()
        });

        let brightest = |image: &crate::engine::Image, channel: usize| -> f32 {
            image.px.iter().map(|p| p[channel]).fold(0.0f32, f32::max)
        };
        assert!(brightest(&base, 3) > 0.0, "the synthetic cube must be visible");
        assert!(
            brightest(&blackbody, 2) > brightest(&base, 2),
            "3000 K blackbody must be bluer than the fixed fire tint"
        );
        assert!(
            brightest(&rgb, 0) > 0.1 && brightest(&rgb, 1) < 0.01,
            "RGB grids must produce a pure red volume"
        );
        assert_eq!(brightest(&thresholded, 3), 0.0, "density threshold must cut the cube");
    }

    #[test]
    fn fire_intensity_scales_fire_without_changing_alpha() {
        let frame = synthetic_frame();
        let camera = Camera::at(Vec3::new(0.0, 0.0, 30.0));
        let shoot = |shading: &VolumeShading| {
            raymarch(
                &camera,
                &frame,
                "density",
                Some("flames"),
                &Mat4::IDENTITY,
                32,
                32,
                shading,
            )
        };
        let base = shoot(&VolumeShading {
            steps: 16,
            ..VolumeShading::default()
        });
        let hot = shoot(&VolumeShading {
            steps: 16,
            fire_intensity: 3.0,
            ..VolumeShading::default()
        });
        assert!(
            base.px.iter().zip(&hot.px).all(|(a, b)| a[3] == b[3]),
            "fire intensity must not change the density-driven alpha"
        );
        let brightest = |image: &crate::engine::Image, channel: usize| -> f32 {
            image.px.iter().map(|p| p[channel]).fold(0.0f32, f32::max)
        };
        assert!(
            brightest(&hot, 0) > brightest(&base, 0) * 2.5,
            "fire radiance must scale with Fire Intensity"
        );
        assert_eq!(
            brightest(&hot, 3),
            brightest(&base, 3),
            "opacity stays identical at higher fire intensity"
        );
    }

    #[test]
    fn solo_modes_isolate_smoke_fire_and_alpha() {
        let frame = synthetic_frame();
        let camera = Camera::at(Vec3::new(0.0, 0.0, 30.0));
        let shoot = |shading: &VolumeShading| {
            raymarch(
                &camera,
                &frame,
                "density",
                Some("flames"),
                &Mat4::IDENTITY,
                32,
                32,
                shading,
            )
        };
        let base = shoot(&VolumeShading {
            steps: 16,
            ..VolumeShading::default()
        });
        let smoke = shoot(&VolumeShading {
            steps: 16,
            solo: VolumeSolo::Smoke,
            ..VolumeShading::default()
        });
        let fire = shoot(&VolumeShading {
            steps: 16,
            solo: VolumeSolo::Fire,
            ..VolumeShading::default()
        });
        let alpha = shoot(&VolumeShading {
            steps: 16,
            solo: VolumeSolo::Alpha,
            ..VolumeShading::default()
        });
        let solid = base
            .px
            .iter()
            .position(|p| p[3] > 0.5)
            .expect("the synthetic cube must cover a pixel");

        // Solo Smoke keeps the density silhouette, painted with the smoke tint.
        let coverage = base.px[solid][3];
        assert!((smoke.px[solid][3] - coverage).abs() < 1e-6);
        let tint = VolumeShading::default().smoke;
        for channel in 0..3 {
            assert!(
                (smoke.px[solid][channel] - tint[channel] * coverage).abs() < 1e-4,
                "solo smoke must show the smoke tint"
            );
        }

        // Solo Alpha is white premultiplied by the same coverage.
        assert!((alpha.px[solid][3] - coverage).abs() < 1e-6);
        for channel in 0..3 {
            assert!(
                (alpha.px[solid][channel] - alpha.px[solid][3]).abs() < 1e-5,
                "solo alpha must be a white matte"
            );
        }

        // Fire solo uses the emission-only radiance; a weaker emission grid
        // also thins its alpha by the heat mask.
        assert!(fire.px[solid][3] > 0.0);
        let dim_base = shoot(&VolumeShading {
            steps: 16,
            emission_gain: 0.25,
            ..VolumeShading::default()
        });
        let dim_fire = shoot(&VolumeShading {
            steps: 16,
            emission_gain: 0.25,
            solo: VolumeSolo::Fire,
            ..VolumeShading::default()
        });
        assert!(
            dim_fire.px[solid][3] > 0.0 && dim_fire.px[solid][3] < dim_base.px[solid][3],
            "solo fire must follow the heat mask"
        );

        // Changing the smoke tint must not alter the isolated fire layer.
        let fire_warm = shoot(&VolumeShading {
            steps: 16,
            smoke: [0.9, 0.2, 0.1],
            solo: VolumeSolo::Fire,
            ..VolumeShading::default()
        });
        assert_eq!(fire.px, fire_warm.px, "smoke tint must not change fire");
    }

    #[test]
    fn solo_index_round_trips() {
        for (index, mode) in [
            (0, VolumeSolo::Off),
            (1, VolumeSolo::Smoke),
            (2, VolumeSolo::Fire),
            (3, VolumeSolo::Alpha),
            (9, VolumeSolo::Off),
        ] {
            assert_eq!(VolumeSolo::from_index(index), mode);
            if index < 4 {
                assert_eq!(mode.index(), index);
            }
        }
        assert_eq!(VolumeSolo::default(), VolumeSolo::Off);
    }

    #[test]
    fn cpu_raymarch_is_visible_and_replayable() {
        let frame = load_frame(&fixture(), 0).unwrap();
        let mut camera = Camera::at(Vec3::new(0.0, 159.0, 200.0));
        camera.focal = 42.0;
        camera.aperture = 36.0;
        let shading = VolumeShading {
            steps: 32,
            ..VolumeShading::default()
        };
        let a = raymarch(
            &camera,
            &frame,
            "density",
            Some("flames"),
            &Mat4::IDENTITY,
            64,
            36,
            &shading,
        );
        let lit = a.px.iter().filter(|p| p[3] > 0.01).count();
        assert!(lit > 0, "the CC0 volume must cover some pixels");
        let b = raymarch(
            &camera,
            &frame,
            "density",
            Some("flames"),
            &Mat4::IDENTITY,
            64,
            36,
            &shading,
        );
        assert_eq!(a.px, b.px, "a frame must replay bit-for-bit");
    }

    #[test]
    fn uniform_scale_pivots_around_the_grid_centre_under_both_axis_conventions() {
        // Bounds of the Embergen gasoline explosion, frame 27: ~205 units
        // across and nowhere near the origin, like most imported volumes.
        let transform = VolumeTransform {
            translation: [-128.5, -128.5, -192.5],
            voxel_size: [1.0; 3],
        };
        let (min, max) = ([55, 63, 0], [211, 195, 205]);
        let centre = grid_center(&transform, min, max);
        assert!((centre.x - 4.5).abs() < 1.0e-5, "{centre:?}");
        assert!((centre.y - 0.5).abs() < 1.0e-5, "{centre:?}");
        assert!((centre.z + 90.0).abs() < 1.0e-5, "{centre:?}");

        let node = Mat4::translation(Vec3::new(3.0, -2.0, 7.0));
        for coordinate_system in [0usize, 1] {
            let axis = if coordinate_system == 0 {
                Mat4::rotation_x(-90.0)
            } else {
                Mat4::IDENTITY
            };
            // Where the centre sits at scale 1 is the anchor every other scale
            // must reproduce.
            let anchor = (node * axis).transform_point(centre);
            for scale in [1.0f32, 0.5, 0.25, 0.1] {
                let parent = node * Mat4::scaling(Vec3::splat(scale)) * axis;
                let pivoted = parent_about_center(&parent, scale, centre);
                let placed = pivoted.transform_point(centre);
                assert!(
                    placed.distance(anchor) < 1.0e-3,
                    "scale {scale} cs {coordinate_system}: centre moved from {anchor:?} to {placed:?}"
                );
                // The bounds corner must land `scale` of the way from the
                // anchor that it would at scale 1.
                let corner = grid_center(&transform, min, min);
                let full = (node * axis).transform_point(corner);
                let shrunk = pivoted.transform_point(corner);
                let expected = anchor + (full - anchor) * scale;
                assert!(
                    shrunk.distance(expected) < 1.0e-3,
                    "scale {scale} cs {coordinate_system}: {shrunk:?} != {expected:?}"
                );
            }
        }
    }

    #[test]
    fn import_fit_centres_the_volume_and_normalises_its_size() {
        let transform = VolumeTransform {
            translation: [-128.5, -128.5, -192.5],
            voxel_size: [1.0; 3],
        };
        let (min, max) = ([55, 63, 0], [211, 195, 205]);
        let (scale, translate) = import_fit(&transform, min, max, 0);
        // Active bounds include the outer half voxel at both ends.
        assert!((scale - IMPORT_TARGET_SIZE / 206.0).abs() < 1.0e-6, "{scale}");
        assert!(scale > 0.001 && scale < 1.0, "imported volumes usually shrink");

        let centre = grid_center(&transform, min, max);
        let parent = Mat4::from_trs(translate, Vec3::ZERO, Vec3::splat(scale))
            * Mat4::rotation_x(-90.0);
        let placed = parent_about_center(&parent, scale, centre).transform_point(centre);
        assert!(
            placed.distance(Vec3::ZERO) < 1.0e-3,
            "auto-fit must land the volume on the origin, got {placed:?}"
        );

        // A one-voxel grid has a physical extent; an empty grid has none.
        let flat = VolumeTransform {
            translation: [0.0; 3],
            voxel_size: [1.0; 3],
        };
        assert_eq!(import_fit(&flat, [0, 0, 0], [0, 0, 0], 0), (2.0, Vec3::ZERO));
        assert_eq!(import_fit(&flat, [1; 3], [0; 3], 0), (1.0, Vec3::ZERO));
    }

    #[test]
    fn import_fit_to_scales_to_a_scene_reference_size() {
        let transform = VolumeTransform {
            translation: [0.0; 3],
            voxel_size: [1.0; 3],
        };
        let (min, max) = ([0, 0, 0], [9, 9, 9]);
        // A 10-unit grid fitted to a 6-unit Cube reference.
        let (scale, _) = import_fit_to(&transform, min, max, 1, 6.0);
        assert!((scale - 0.6).abs() < 1.0e-6, "{scale}");
        // The same extent keeps the legacy 2-unit default for bad targets.
        for bad in [0.0, -3.0, f32::NAN, f32::INFINITY] {
            let (fallback, _) = import_fit_to(&transform, min, max, 1, bad);
            assert!((fallback - IMPORT_TARGET_SIZE / 10.0).abs() < 1.0e-6, "{bad}: {fallback}");
        }
    }

    #[test]
    fn density_reference_and_final_quality_are_independent_of_frame_peak_and_manual_steps() {
        let reference = DensityNormalization::FixedReference(2.0);
        assert_eq!(reference.unit(1.0), reference.unit(4.0));
        assert_eq!(reference.unit(1.0), REFERENCE_DENSITY_PEAK / 2.0);
        assert_ne!(DensityNormalization::PerFramePeak.unit(1.0), DensityNormalization::PerFramePeak.unit(4.0));
        assert_eq!(DensityNormalization::Raw.unit(4.0), 1.0);
        assert_eq!(VolumeQuality::Draft.steps(200), 48);
        assert_eq!(VolumeQuality::Final.ray_steps(256, [1.0, 0.5, 0.0], 300.0), 600);
        assert_eq!(VolumeQuality::Final.ray_steps(256, [2.0, 0.0, 0.0], 5000.0), 1024);
    }

    #[test]
    fn vector_grids_decode_and_velocity_streaks_smear_the_density() {
        let frame = synthetic_frame();
        let mut with_vector = frame.clone();
        let mut vectors = Vec::new();
        for z in [-8, 0] {
            for y in [-8, 0] {
                for x in [-8, 0] {
                    vectors.push(VolumeVectorVoxel {
                        coord: [x, y, z],
                        value: [3.0, 0.0, 0.0],
                        scale: 8.0,
                    });
                }
            }
        }
        let vector_grid = VolumeGrid {
            name: "velocity".into(),
            grid_type: "Tree_vec3s_5_4_3".into(),
            bbox_min: [-8, -8, -8],
            bbox_max: [7, 7, 7],
            voxel_count: 4096,
            half_float: false,
            sampled: true,
            transform: VolumeTransform {
                translation: [0.0; 3],
                voxel_size: [1.0; 3],
            },
            values: Vec::new(),
            vectors,
        };
        assert!(vector_grid.is_vector());
        let sampler = vector_grid.vector_sampler().expect("vector sampler");
        let sample = sampler.sample([3.5, 2.5, -1.0]);
        assert!(
            (sample[0] - 3.0).abs() < 1e-4 && sample[1].abs() < 1e-5 && sample[2].abs() < 1e-5,
            "velocity tile should sample uniformly: {sample:?}"
        );
        assert_eq!(sampler.grid_displacement([3.0, 0.0, 0.0]), [3.0, 0.0, 0.0]);
        with_vector.grids.push(vector_grid);

        let camera = Camera::at(Vec3::new(0.0, 0.0, 30.0));
        let plain = VolumeShading {
            steps: 24,
            ..VolumeShading::default()
        };
        let streaked = VolumeShading {
            steps: 24,
            velocity_streaks: 1.0,
            ..VolumeShading::default()
        };
        let base = raymarch(
            &camera, &frame, "density", Some("flames"), &Mat4::IDENTITY, 32, 32, &plain,
        );
        // A vector grid alone changes nothing until streaks are enabled.
        let untouched = raymarch(
            &camera, &with_vector, "density", Some("flames"), &Mat4::IDENTITY, 32, 32, &plain,
        );
        assert_eq!(base.px, untouched.px);
        let smeared = raymarch(
            &camera, &with_vector, "density", Some("flames"), &Mat4::IDENTITY, 32, 32, &streaked,
        );
        let mut total = 0.0f64;
        for (a, b) in base.px.iter().zip(smeared.px.iter()) {
            for channel in 0..4 {
                total += (a[channel] - b[channel]).abs() as f64;
            }
        }
        let mean = total / (32.0 * 32.0 * 4.0);
        assert!(
            mean > 1e-4,
            "velocity streaks should advect the density, mean delta {mean}"
        );
    }

    #[test]
    fn empty_grid_bbox_does_not_allocate_dense_storage() {
        let grid = VolumeGrid {
            name: "density".into(),
            grid_type: "Tree_float_5_4_3_HalfFloat".into(),
            bbox_min: [i32::MAX; 3],
            bbox_max: [i32::MIN; 3],
            voxel_count: 0,
            half_float: true,
            sampled: false,
            transform: VolumeTransform {
                translation: [0.0; 3],
                voxel_size: [0.0; 3],
            },
            values: Vec::new(),
            vectors: Vec::new(),
        };
        let sampler = grid.sampler();
        assert_eq!(sampler.sample([0.0, 0.0, 0.0]), 0.0);
    }

    fn direct_light(world: Mat4, cast_shadow: bool) -> CompiledLight {
        CompiledLight {
            node: 1,
            name: "Sun".into(),
            kind: LightKind::Direct,
            colour: [1.0, 1.0, 1.0],
            intensity: 1.0,
            range: 100.0,
            world,
            area_width: 2.0,
            area_height: 2.0,
            area_samples: 4,
            spot_angle: 35.0,
            spot_penumbra: 0.25,
            hdri_path: String::new(),
            hdri_rotation: 0.0,
            hdri_samples: 32,
            hdri_specular: 1.0,
            hdri_ao_strength: 0.0,
            hdri_ao_samples: 8,
            hdri_ao_radius: 5.0,
            hdri_map: None,
            cast_shadow,
            shadow_softness: 0.0,
            shadow_bias: 0.01,
            self_shadow: false,
            link_mode: super::super::compile::LightLinkMode::All,
            link_targets: Vec::new(),
        }
    }

    #[test]
    fn opaque_depth_clips_the_volume_ray() {
        let frame = synthetic_frame();
        let camera = Camera::at(Vec3::new(0.0, 0.0, 30.0));
        let shading = VolumeShading {
            steps: 24,
            ..VolumeShading::default()
        };
        let (w, h) = (32usize, 32usize);
        let shoot = |occlusion: Option<&[f32]>| {
            raymarch_lit(
                &camera,
                &frame,
                "density",
                None,
                &Mat4::IDENTITY,
                w,
                h,
                &shading,
                None,
                occlusion,
            )
        };
        let base = shoot(None);
        let centre = (h / 2) * w + w / 2;
        assert!(base.px[centre][3] > 0.3, "the synthetic cube must cover the centre");

        // A depth buffer with nothing in front leaves the volume unchanged.
        let open = shoot(Some(&vec![f32::INFINITY; w * h]));
        assert!(
            open.px.iter().zip(&base.px).all(|(a, b)| a == b),
            "an empty depth buffer must not change the volume"
        );
        // Geometry far behind the volume is also a no-op.
        let behind = shoot(Some(&vec![1000.0; w * h]));
        assert!(behind.px.iter().zip(&base.px).all(|(a, b)| a == b));

        // Geometry right in front of the camera hides the whole volume.
        let hidden = shoot(Some(&vec![1.0; w * h]));
        assert!(hidden.px.iter().all(|p| p[3] == 0.0), "a surface at 1 unit must hide the volume");

        // Half the screen occluded: only that half loses the volume.
        let mut half = vec![f32::INFINITY; w * h];
        for y in 0..h {
            for x in 0..w / 2 {
                half[y * w + x] = 1.0;
            }
        }
        let cut = shoot(Some(&half));
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if x < w / 2 {
                    assert_eq!(cut.px[i][3], 0.0, "occluded half must be empty at {x},{y}");
                } else {
                    assert_eq!(cut.px[i], base.px[i], "open half must match the reference at {x},{y}");
                }
            }
        }

        // A surface crossing the middle of the cube keeps the front half of
        // the ray and drops the back half.
        let middle = shoot(Some(&vec![26.0; w * h]));
        let alpha = middle.px[centre][3];
        assert!(
            alpha > 0.0 && alpha < base.px[centre][3] - 1e-4,
            "a surface inside the volume must cut it: alpha {alpha} vs {}",
            base.px[centre][3]
        );
    }

    #[test]
    fn raymarch_lit_deep_emits_camera_distance_samples_and_matches_flat() {
        let frame = synthetic_frame();
        let camera = Camera::at(Vec3::new(0.0, 0.0, 30.0));
        let shading = VolumeShading {
            steps: 24,
            ..VolumeShading::default()
        };
        let (w, h) = (32usize, 32usize);
        let centre = (h / 2) * w + w / 2;
        let flat = raymarch_lit(
            &camera,
            &frame,
            "density",
            None,
            &Mat4::IDENTITY,
            w,
            h,
            &shading,
            None,
            None,
        );
        let (deep_flat, samples) = raymarch_lit_deep(
            &camera,
            &frame,
            "density",
            None,
            &Mat4::IDENTITY,
            w,
            h,
            &shading,
            None,
            None,
        );
        assert_eq!(deep_flat.px, flat.px, "collecting deep samples must not alter the flat render");
        assert_eq!(samples.pixels.len(), w * h);
        let ray = &samples.pixels[centre];
        assert!(ray.len() > 3, "the density ray must produce multiple deep samples");
        // The synthetic cube spans z = -8..8 in world units, 22..38 away from
        // the camera at z = 30.
        for window in ray.windows(2) {
            assert!(window[0].0 <= window[1].0, "volume samples must be front-to-back");
        }
        assert!(ray[0].0 >= 21.0 && ray[0].0 < 38.0, "unexpected front depth: {}", ray[0].0);
        assert!(ray.last().unwrap().0 <= 38.5, "unexpected back depth: {}", ray.last().unwrap().0);
        // Flattening the emitted samples reproduces the flat raymarch.
        let mut acc = [0.0f32; 4];
        for &(_, s) in ray {
            let behind = 1.0 - acc[3].clamp(0.0, 1.0);
            for c in 0..4 {
                acc[c] += behind * s[c];
            }
        }
        for c in 0..4 {
            assert!((acc[c] - flat.px[centre][c]).abs() < 1e-5, "flatten mismatch on channel {c}");
        }

        // Occlusion clips the deep samples exactly where it clips the flat ray.
        let occlusion = vec![26.0f32; w * h];
        let (_, clipped) = raymarch_lit_deep(
            &camera,
            &frame,
            "density",
            None,
            &Mat4::IDENTITY,
            w,
            h,
            &shading,
            None,
            Some(&occlusion),
        );
        assert!(
            !clipped.pixels[centre].is_empty(),
            "the front half of the volume must still emit deep samples"
        );
        assert!(
            clipped.pixels[centre].iter().all(|&(z, _)| z <= 26.0),
            "no deep sample may lie behind the opaque surface"
        );
        assert!(
            clipped.pixels[centre]
                .iter()
                .map(|&(_, s)| s[3])
                .sum::<f32>()
                < ray.iter().map(|&(_, s)| s[3]).sum::<f32>(),
            "clipping must reduce the total emitted opacity"
        );
    }

    #[test]
    fn scene_lights_and_self_shadow_shape_the_smoke() {
        let frame = synthetic_frame();
        let camera = Camera::at(Vec3::new(0.0, 0.0, 30.0));
        let shading = VolumeShading {
            steps: 24,
            ..VolumeShading::default()
        };
        let centre = 16 * 32 + 16;
        let shoot = |lights: &[CompiledLight], occluders: &[Occluder], shading: &VolumeShading| {
            let context = VolumeLightContext {
                lights,
                occluders,
                receiver: NodeId::MAX,
            };
            raymarch_lit(
                &camera,
                &frame,
                "density",
                None,
                &Mat4::IDENTITY,
                32,
                32,
                shading,
                Some(&context),
                None,
            )
        };
        let unlit = shoot(&[], &[], &shading);

        // A white direct light from the camera side reproduces the unlit
        // smoke at the centre of the frame (normal faces the light).
        let front = direct_light(Mat4::IDENTITY, false);
        let lit = shoot(&[front.clone()], &[], &shading);
        assert!(
            lit.px.iter().zip(&unlit.px).all(|(a, b)| (a[3] - b[3]).abs() < 1e-6),
            "lighting must never change the density-driven alpha"
        );
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(
            close(lit.px[centre][0], unlit.px[centre][0]),
            "front-lit smoke should match the unlit tint: {} vs {}",
            lit.px[centre][0],
            unlit.px[centre][0]
        );
        // Off-axis rays face the light obliquely, so the edges are darker.
        let corner = 2 * 32 + 16;
        assert!(lit.px[corner][0] < unlit.px[corner][0] - 1e-3, "grazing rays must darken");

        // A light behind the volume leaves the camera-facing side dark while
        // the opacity stays identical.
        let back = direct_light(Mat4::rotation_y(180.0), false);
        let dark = shoot(&[back], &[], &shading);
        assert!((dark.px[centre][3] - unlit.px[centre][3]).abs() < 1e-6);
        assert!(
            dark.px[centre][0] < 1e-4 && dark.px[centre][1] < 1e-4 && dark.px[centre][2] < 1e-4,
            "back-lit smoke should be dark, got {:?}",
            dark.px[centre]
        );

        // Scene Light Response 0 keeps the legacy unlit look even with lights.
        let off = VolumeShading {
            lighting: 0.0,
            ..shading.clone()
        };
        let legacy = shoot(&[front.clone()], &[], &off);
        assert!(legacy.px.iter().zip(&unlit.px).all(|(a, b)| a == b));

        // Self-shadowing darkens smoke when the light ray crosses density.
        let shadowing = direct_light(Mat4::IDENTITY, true);
        let occluded = shoot(&[shadowing.clone()], &[], &shading);
        assert!(
            occluded.px[centre][0] < unlit.px[centre][0] * 0.7,
            "density self-shadow must darken the smoke: {} vs {}",
            occluded.px[centre][0],
            unlit.px[centre][0]
        );
        let no_self = VolumeShading {
            self_shadow: 0.0,
            ..shading.clone()
        };
        let clear = shoot(&[shadowing], &[], &no_self);
        assert!(
            close(clear.px[centre][0], unlit.px[centre][0]),
            "Self Shadow 0 must restore the unoccluded light"
        );

        // A mesh occluder between the light and the volume blocks the light.
        let occluders = vec![Occluder {
            node: 99,
            triangles: vec![[
                Vec3::new(-50.0, -50.0, 20.0),
                Vec3::new(50.0, -50.0, 20.0),
                Vec3::new(50.0, 50.0, 20.0),
            ]],
        }];
        let blocked = shoot(&[direct_light(Mat4::IDENTITY, true)], &occluders, &no_self);
        assert!(
            blocked.px[centre][0] < 1e-4,
            "a shadow-casting mesh must block the light, got {:?}",
            blocked.px[centre]
        );
        // With shadows disabled on the light, the same mesh has no effect.
        let ignored = shoot(&[direct_light(Mat4::IDENTITY, false)], &occluders, &no_self);
        assert!(close(ignored.px[centre][0], unlit.px[centre][0]));
    }
}
