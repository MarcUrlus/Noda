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
use super::math::{Mat4, Vec3, Vec4};

/// One entry from a sparse grid: an active tile or a leaf voxel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeVoxel {
    /// Grid-space coordinate of the sample.
    pub coord: [i32; 3],
    pub value: f32,
    /// `8` for an active tile, `1` for a leaf voxel.
    pub scale: f32,
}

/// A scalar grid from one VDB frame.
#[derive(Clone, Debug)]
pub struct VolumeGrid {
    pub name: String,
    pub grid_type: String,
    pub bbox_min: [i32; 3],
    pub bbox_max: [i32; 3],
    /// Active voxel count recorded by the file, with tiles expanded.
    pub voxel_count: i64,
    pub half_float: bool,
    /// True when the grid's values were decoded. Vector grids keep their
    /// metadata but are not sampled yet.
    pub sampled: bool,
    pub transform: VolumeTransform,
    pub values: Vec<VolumeVoxel>,
}

impl VolumeGrid {
    /// Sum of the tree's occupancy, including active tiles expanded to voxels.
    pub fn active_voxels(&self) -> usize {
        self.values
            .iter()
            .map(|v| (v.scale * v.scale * v.scale) as usize)
            .sum()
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

/// Returns `(scale, translate)` in node parameter space.
pub fn import_fit(
    transform: &VolumeTransform,
    min: [i32; 3],
    max: [i32; 3],
    coordinate_system: usize,
) -> (f32, Vec3) {
    let centre = grid_center(transform, min, max);
    let mut extent = 0.0f32;
    for axis in 0..3 {
        let size = (max[axis] - min[axis]) as f64 * transform.voxel_size[axis].abs();
        extent = extent.max(size as f32);
    }
    if !extent.is_finite() || extent <= 1.0e-4 {
        return (1.0, Vec3::ZERO);
    }
    let scale = (IMPORT_TARGET_SIZE / extent).clamp(1.0e-3, 100.0);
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

/// Read every grid in one `.vdb` file. Scalar grids are sampled; vector grids
/// keep their metadata so the UI can list them without pretending to decode
/// values the renderer cannot use yet.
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
            });
        } else {
            // Vector grids need a three-component accessor the renderer does
            // not have yet. Keep the descriptor and skip the values entirely.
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
    let number = (first + frame.saturating_sub(start).saturating_mul(step)).clamp(first, last);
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

/// Fixed-function look used by the CPU reference raymarch and shared with the
/// GPU path. Grid names are carried here so both backends resolve the same
/// fields from a frame.
#[derive(Clone, Debug)]
pub struct VolumeShading {
    pub density_scale: f32,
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
    /// Temperature grid read by `EmissionMode::Blackbody`.
    pub temperature_grid: String,
    /// Multiplier converting temperature grid units to kelvin.
    pub temperature_scale: f32,
    /// Red, green and blue grids used by `EmissionMode::RgbGrids`.
    pub rgb_grids: [String; 3],
}

impl Default for VolumeShading {
    fn default() -> Self {
        Self {
            density_scale: 55.0,
            density_threshold: 0.0,
            density_gamma: 1.0,
            steps: 96,
            smoke: [0.18, 0.20, 0.24],
            fire: [1.0, 0.42, 0.09],
            emission_mode: EmissionMode::Heat,
            emission_gain: 2.0,
            temperature_grid: "temperature".to_string(),
            temperature_scale: 1.0,
            rgb_grids: [String::new(), String::new(), String::new()],
        }
    }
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

fn ray_box(lo: [f32; 3], hi: [f32; 3], origin: [f32; 3], dir: [f32; 3]) -> Option<(f32, f32)> {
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
    let mut out = crate::engine::Image::new(width.max(1), height.max(1));
    if width == 0 || height == 0 || shading.steps == 0 {
        return out;
    }
    let Some(density_grid) = frame.grid(density_name) else {
        return out;
    };
    let density_unit = density_unit(
        density_grid.min_max().map_or(0.0, |(_, peak)| peak),
    );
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
    let aspect = width as f32 / height as f32;
    let inverse_view_projection = camera.view_projection(aspect).inverse();
    let parent_inverse = parent.inverse();
    let (lo, hi) = density.bounds();
    let steps = shading.steps.max(1);
    let density_scale = shading.density_scale.max(0.0);

    out.px.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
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
            let Some((start, end)) = ray_box(lo, hi, origin, dir) else {
                continue;
            };
            if end <= start {
                continue;
            }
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
                let raw = density.sample(point).max(0.0) * density_unit;
                let d = ((raw - shading.density_threshold).max(0.0) * density_scale)
                    .powf(shading.density_gamma.max(0.01));
                if d > 1e-5 {
                    let a = 1.0 - (-d * dt).exp();
                    let heat = emission
                        .as_ref()
                        .map(|grid| (grid.sample(point).max(0.0) * shading.emission_gain).clamp(0.0, 1.0));
                    let shade = match shading.emission_mode {
                        EmissionMode::Heat => {
                            lerp_colour(shading.smoke, shading.fire, heat.unwrap_or(0.0))
                        }
                        EmissionMode::Blackbody => match &temperature {
                            Some(grid) => {
                                let kelvin = grid.sample(point).max(0.0) * shading.temperature_scale;
                                if kelvin >= 1000.0 {
                                    let rgb = blackbody_rgb(kelvin);
                                    let gain = shading.emission_gain.max(0.0);
                                    [rgb[0] * gain, rgb[1] * gain, rgb[2] * gain]
                                } else {
                                    lerp_colour(shading.smoke, shading.fire, heat.unwrap_or(0.0))
                                }
                            }
                            None => lerp_colour(shading.smoke, shading.fire, heat.unwrap_or(0.0)),
                        },
                        EmissionMode::RgbGrids => {
                            if rgb_ready {
                                let intensity = heat.unwrap_or(1.0);
                                [
                                    rgb[0].as_ref().map_or(0.0, |g| g.sample(point).max(0.0).clamp(0.0, 1.0)) * intensity,
                                    rgb[1].as_ref().map_or(0.0, |g| g.sample(point).max(0.0).clamp(0.0, 1.0)) * intensity,
                                    rgb[2].as_ref().map_or(0.0, |g| g.sample(point).max(0.0).clamp(0.0, 1.0)) * intensity,
                                ]
                            } else {
                                lerp_colour(shading.smoke, shading.fire, heat.unwrap_or(0.0))
                            }
                        }
                    };
                    let contribution = (1.0 - alpha) * a;
                    for channel in 0..3 {
                        colour[channel] += shade[channel] * contribution;
                    }
                    alpha += contribution;
                    if alpha > 0.995 {
                        break;
                    }
                }
                t += dt;
            }
            *pixel = [colour[0], colour[1], colour[2], alpha.min(1.0)];
        }
    });
    out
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
        // The largest axis spans 205 voxels; fit it into a 2-unit box.
        assert!((scale - IMPORT_TARGET_SIZE / 205.0).abs() < 1.0e-6, "{scale}");
        assert!(scale > 0.001 && scale < 1.0, "imported volumes usually shrink");

        let centre = grid_center(&transform, min, max);
        let parent = Mat4::from_trs(translate, Vec3::ZERO, Vec3::splat(scale))
            * Mat4::rotation_x(-90.0);
        let placed = parent_about_center(&parent, scale, centre).transform_point(centre);
        assert!(
            placed.distance(Vec3::ZERO) < 1.0e-3,
            "auto-fit must land the volume on the origin, got {placed:?}"
        );

        // A tiny or degenerate grid keeps a sane identity placement.
        let flat = VolumeTransform {
            translation: [0.0; 3],
            voxel_size: [1.0; 3],
        };
        assert_eq!(import_fit(&flat, [0, 0, 0], [0, 0, 0], 0), (1.0, Vec3::ZERO));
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
        };
        let sampler = grid.sampler();
        assert_eq!(sampler.sample([0.0, 0.0, 0.0]), 0.0);
    }
}
