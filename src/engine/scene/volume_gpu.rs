//! NanoVDB-backed data preparation for the GPU volume pass.
//!
//! OpenVDB-rs reads the sparse `.vdb` tree and converts the selected scalar
//! grids to NanoVDB, the pointer-free representation designed for GPU upload.
//! The NanoVDB accessor is then used to bake the small, bounded four-channel
//! sample the WGSL raymarcher reads:
//!
//! * `x` — density,
//! * `y` — emission intensity,
//! * `z` — blackbody temperature in kelvin, or three 8-bit RGB channels
//!   packed into the 24 low bits of the float,
//! * `w` — reserved.
//!
//! Keeping the GPU payload dense makes the shader independent of the NanoVDB
//! node ABI while preserving exactly the values and transforms the CPU path
//! uses. Large volumes are downsampled by an integer stride before upload.

use std::fmt;
use std::path::{Path, PathBuf};

use vdb::nanovdb::{create_nano_grid, GridHandle, ReadAccessor};
use vdb::math::Vec3d;
use vdb::Coord;

use super::volume::{EmissionMode, VolumeQuality, VolumeShading, VolumeTransform};

/// Upper bound for one uploaded volume. Four f32 per voxel keeps this at
/// roughly 96 MB of GPU memory.
const MAX_GPU_VOXELS: usize = 6_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuVolumeError {
    /// The file could not be opened or parsed.
    Io(String),
    /// A requested grid was missing or not scalar.
    Grid(String),
    /// The NanoVDB buffer did not pass validation.
    NanoVdb(String),
    /// The source grid had no active voxels.
    Empty,
    /// Final quality would require discarding source samples on GPU.
    FullResolutionRequired,
    /// The dense upload would exceed the budget even after reduction.
    BakeBudget,
}

impl fmt::Display for GpuVolumeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cannot read VDB file: {error}"),
            Self::Grid(error) => write!(f, "invalid volume grid: {error}"),
            Self::NanoVdb(error) => write!(f, "invalid NanoVDB grid: {error}"),
            Self::Empty => f.write_str("VDB grid has no active voxels"),
            Self::FullResolutionRequired => f.write_str("VDB Final keeps source voxels; the GPU would have to reduce the grid"),
            Self::BakeBudget => f.write_str("dense VDB bake exceeds the GPU budget"),
        }
    }
}

impl std::error::Error for GpuVolumeError {}

/// A bounded, GPU-ready sample buffer for one VDB frame.
#[derive(Clone, Debug)]
pub struct GpuVolumeBuffer {
    /// Source file, kept for diagnostics.
    pub path: PathBuf,
    /// Density grid name.
    pub density_grid: String,
    /// Emission grid name, when one was requested.
    pub emission_grid: Option<String>,
    /// Sample layout expected by the shader.
    pub mode: EmissionMode,
    /// Lower corner in the density grid's index space.
    pub min: [i32; 3],
    /// Upper corner in the original density grid's index space (inclusive).
    pub source_max: [i32; 3],
    /// Mapping of the original grid, shared with the CPU placement path.
    pub source_transform: VolumeTransform,
    /// Number of uploaded samples along each axis.
    pub dims: [u32; 3],
    /// Integer downsample factor applied during baking.
    pub stride: u32,
    /// Multiplier mapping the source density peak to the reference unit.
    pub density_unit: f32,
    /// Mapping from uploaded voxel coordinates to world space.
    pub transform: VolumeTransform,
    /// Near/far faces of the source grid in zero-based baked coordinates.
    pub sampling_bounds: ([f32; 3], [f32; 3]),
    /// Four interleaved floats per voxel, x-major then y then z.
    pub samples: Vec<f32>,
    /// Size of the validated NanoVDB density buffer.
    pub nano_bytes: usize,
    /// Active voxel count reported by NanoVDB.
    pub active_voxels: u64,
}

impl GpuVolumeBuffer {
    /// Number of `vec4<f32>` samples in the storage buffer.
    pub fn sample_count(&self) -> usize {
        self.samples.len() / 4
    }
}

/// Pack three 0..1 colours into the 24 low bits of an f32 payload.
pub fn pack_rgb(rgb: [f32; 3]) -> f32 {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let bits = byte(rgb[0]) | (byte(rgb[1]) << 8) | (byte(rgb[2]) << 16);
    // Bias into the normal float range with an exponent whose low 24 bits are
    // zero: some GPU drivers flush denormals, and the bias must not pollute
    // the packed colour when the shader masks it back out.
    f32::from_bits(0x3f00_0000 | bits)
}

/// Inverse of [`pack_rgb`], used by tests to verify the shader payload.
pub fn unpack_rgb(packed: f32) -> [f32; 3] {
    let bits = packed.to_bits() & 0x00ff_ffff;
    [
        (bits & 0xff) as f32 / 255.0,
        ((bits >> 8) & 0xff) as f32 / 255.0,
        ((bits >> 16) & 0xff) as f32 / 255.0,
    ]
}

/// Check the ABI-critical properties of a generated NanoVDB buffer.
fn validate(handle: &GridHandle, expected_name: &str) -> Result<(), GpuVolumeError> {
    if handle.data().as_ptr() as usize % vdb::nanovdb::DATA_ALIGNMENT != 0 {
        return Err(GpuVolumeError::NanoVdb("buffer is not 32-byte aligned".into()));
    }
    if handle.grid_count() != 1 {
        return Err(GpuVolumeError::NanoVdb(format!(
            "expected one grid, found {}",
            handle.grid_count()
        )));
    }
    let header = handle.header(0).ok_or_else(|| {
        GpuVolumeError::NanoVdb("missing grid header".into())
    })?;
    if header.grid_type() != vdb::nanovdb::GridType::Float {
        return Err(GpuVolumeError::NanoVdb(format!(
            "expected a float grid, found {}",
            header.grid_type().as_str()
        )));
    }
    if header.grid_name() != expected_name {
        return Err(GpuVolumeError::NanoVdb(format!(
            "expected grid '{expected_name}', found '{}'",
            header.grid_name()
        )));
    }
    if handle.grid::<f32>(0).is_none() {
        return Err(GpuVolumeError::NanoVdb("typed grid view failed".into()));
    }
    Ok(())
}

fn grid_transform(grid: &vdb::Grid<f32>) -> VolumeTransform {
    let translation = grid.transform().index_to_world_coord(Coord::origin()).as_array();
    let voxel_size = grid.transform().voxel_size().as_array();
    VolumeTransform { translation, voxel_size }
}

fn same_transform(a: &VolumeTransform, b: &VolumeTransform) -> bool {
    (0..3).all(|axis| {
        (a.translation[axis] - b.translation[axis]).abs() < 1e-6
            && (a.voxel_size[axis] - b.voxel_size[axis]).abs() < 1e-6
    })
}

/// Define the baked lattice without moving its first sample or expanding the
/// source ray interval. Sample i maps to source index min + i * stride.
fn baked_domain(
    source: VolumeTransform, min: [i32; 3], max: [i32; 3], stride: u32,
) -> (VolumeTransform, ([f32; 3], [f32; 3])) {
    let step = f64::from(stride);
    let transform = VolumeTransform {
        translation: std::array::from_fn(|i| source.translation[i] + f64::from(min[i]) * source.voxel_size[i]),
        voxel_size: source.voxel_size.map(|s| s * step),
    };
    let lo = [-0.5 / stride as f32; 3];
    let hi = std::array::from_fn(|i| ((f64::from(max[i]) - f64::from(min[i]) + 0.5) / step) as f32);
    (transform, (lo, hi))
}

/// Pick the smallest integer stride that keeps the dense upload bounded.
fn choose_stride(dims: [usize; 3], limit: usize) -> u32 {
    let count = |stride: usize| -> usize {
        dims.iter()
            .map(|d| d.div_ceil(stride).max(1))
            .fold(1usize, |a, b| a.saturating_mul(b))
    };
    let mut stride = 1usize;
    while count(stride) > limit && stride < 64 {
        stride += 1;
    }
    stride as u32
}

/// Convert a named grid to NanoVDB and keep the source grid for its transform.
fn prepare_grid<'a>(
    grids: &'a [vdb::AnyGrid],
    name: &str,
) -> Option<(&'a vdb::Grid<f32>, GridHandle)> {
    let grid = grids
        .iter()
        .find(|g| g.name().eq_ignore_ascii_case(name))
        .and_then(|g| g.as_float())?;
    let handle = create_nano_grid::<f32, f32>(grid);
    validate(&handle, grid.name()).ok()?;
    Some((grid, handle))
}

/// Trilinear lookup through a NanoVDB accessor at fractional index coords.
fn sample_accessor(accessor: &ReadAccessor<'_, f32>, point: [f64; 3]) -> f32 {
    let base = [
        point[0].floor() as i32,
        point[1].floor() as i32,
        point[2].floor() as i32,
    ];
    let weight = [
        (point[0] - base[0] as f64) as f32,
        (point[1] - base[1] as f64) as f32,
        (point[2] - base[2] as f64) as f32,
    ];
    let mut total = 0.0f32;
    for z in 0..2 {
        for y in 0..2 {
            for x in 0..2 {
                let w = (if x == 0 { 1.0 - weight[0] } else { weight[0] })
                    * (if y == 0 { 1.0 - weight[1] } else { weight[1] })
                    * (if z == 0 { 1.0 - weight[2] } else { weight[2] });
                if w == 0.0 {
                    continue;
                }
                total += w * accessor.get_value(Coord::new(
                    base[0] + x as i32,
                    base[1] + y as i32,
                    base[2] + z as i32,
                ));
            }
        }
    }
    total.max(0.0)
}

/// Read an auxiliary grid at a density-grid voxel, resampling through world
/// space when the two grids use different transforms.
fn sample_aux(
    accessor: &ReadAccessor<'_, f32>,
    grid: Option<&vdb::Grid<f32>>,
    density_transform: &VolumeTransform,
    coord: Coord,
) -> f32 {
    let Some(grid) = grid else {
        return 0.0;
    };
    if same_transform(density_transform, &grid_transform(grid)) {
        return accessor.get_value(coord).max(0.0);
    }
    let world = Vec3d::new(
        density_transform.translation[0] + coord.0[0] as f64 * density_transform.voxel_size[0],
        density_transform.translation[1] + coord.0[1] as f64 * density_transform.voxel_size[1],
        density_transform.translation[2] + coord.0[2] as f64 * density_transform.voxel_size[2],
    );
    let point = grid.transform().world_to_index(world);
    sample_accessor(accessor, point.as_array())
}

/// Read a VDB frame, convert its scalar grids to NanoVDB and bake the bounded
/// four-channel samples consumed by the GPU raymarch pass.
pub fn build_from_file(
    path: &Path,
    density_name: &str,
    emission_name: Option<&str>,
    shading: &VolumeShading,
) -> Result<GpuVolumeBuffer, GpuVolumeError> {
    let file = vdb::io::File::open(path).map_err(|e| GpuVolumeError::Io(e.to_string()))?;
    let grids = file
        .read_grids()
        .map_err(|e| GpuVolumeError::Io(e.to_string()))?;

    let (density, density_handle) = prepare_grid(&grids, density_name).ok_or_else(|| {
        GpuVolumeError::Grid(format!("'{density_name}' is not a readable float grid"))
    })?;
    let density_accessor = density_handle
        .grid::<f32>(0)
        .ok_or_else(|| GpuVolumeError::NanoVdb("density grid view failed".into()))?
        .accessor();

    let bbox = density.eval_active_voxel_bbox();
    if bbox.is_empty() {
        return Err(GpuVolumeError::Empty);
    }
    let min = [bbox.min.0[0], bbox.min.0[1], bbox.min.0[2]];
    let source_max = [bbox.max.0[0], bbox.max.0[1], bbox.max.0[2]];
    let full_dims: [usize; 3] = std::array::from_fn(|i| {
        (i64::from(source_max[i]) - i64::from(min[i]) + 1) as usize
    });
    let stride = choose_stride(full_dims, MAX_GPU_VOXELS);
    if stride > 1 && shading.quality == VolumeQuality::Final {
        return Err(GpuVolumeError::FullResolutionRequired);
    }
    let cells = full_dims.map(|d| d.div_ceil(stride as usize));
    let count = cells.iter().fold(1usize, |a, b| a.saturating_mul(*b));
    if count > MAX_GPU_VOXELS { return Err(GpuVolumeError::BakeBudget); }
    let dims = cells.map(|d| d as u32);

    let density_peak = density
        .tree()
        .iter_values_on()
        .fold(0.0f32, |peak, item| peak.max(item.value));
    let density_unit = shading.density_mode.unit(density_peak);
    let density_transform = grid_transform(density);
    let (baked_transform, sampling_bounds) = baked_domain(density_transform, min, source_max, stride);

    // Auxiliary grids stay alive with their NanoVDB handles while baking.
    let emission = emission_name.and_then(|name| prepare_grid(&grids, name));
    let temperature = if shading.emission_mode == EmissionMode::Blackbody {
        prepare_grid(&grids, &shading.temperature_grid)
    } else {
        None
    };
    let rgb: Vec<Option<(&vdb::Grid<f32>, GridHandle)>> = if shading.emission_mode == EmissionMode::RgbGrids
    {
        shading.rgb_grids.iter().map(|name| prepare_grid(&grids, name)).collect()
    } else {
        Vec::new()
    };

    let emission_accessor = emission
        .as_ref()
        .and_then(|(_, handle)| handle.grid::<f32>(0))
        .map(|grid| grid.accessor());
    let temperature_accessor = temperature
        .as_ref()
        .and_then(|(_, handle)| handle.grid::<f32>(0))
        .map(|grid| grid.accessor());
    let rgb_accessors: Vec<Option<ReadAccessor<'_, f32>>> = rgb
        .iter()
        .map(|entry| {
            entry
                .as_ref()
                .and_then(|(_, handle)| handle.grid::<f32>(0))
                .map(|grid| grid.accessor())
        })
        .collect();
    let rgb_ready = rgb_accessors.len() == 3 && rgb_accessors.iter().all(Option::is_some);
    let emission_grid_ref = emission.as_ref().map(|(grid, _)| *grid);

    let mut samples = vec![0.0f32; count * 4];
    let step = stride as i32;
    for k in 0..dims[2] as usize {
        for j in 0..dims[1] as usize {
            for i in 0..dims[0] as usize {
                let coord = Coord::new(
                    min[0] + i as i32 * step,
                    min[1] + j as i32 * step,
                    min[2] + k as i32 * step,
                );
                let density_value = density_accessor.get_value(coord).max(0.0);
                let emission_value = emission_accessor.as_ref().map_or(0.0, |accessor| {
                    sample_aux(accessor, emission_grid_ref, &density_transform, coord)
                });
                let extra = match shading.emission_mode {
                    EmissionMode::Blackbody => temperature_accessor.as_ref().map_or(0.0, |accessor| {
                        sample_aux(
                            accessor,
                            temperature.as_ref().map(|(grid, _)| *grid),
                            &density_transform,
                            coord,
                        ) * shading.temperature_scale
                    }),
                    EmissionMode::RgbGrids => {
                        if rgb_ready {
                            let mut colour = [0.0f32; 3];
                            for channel in 0..3 {
                                let accessor = rgb_accessors[channel].as_ref().expect("rgb_ready");
                                colour[channel] = sample_aux(
                                    accessor,
                                    rgb[channel].as_ref().map(|(grid, _)| *grid),
                                    &density_transform,
                                    coord,
                                );
                            }
                            pack_rgb(colour)
                        } else {
                            0.0
                        }
                    }
                    EmissionMode::Heat => 0.0,
                };
                let out = (i + dims[0] as usize * (j + dims[1] as usize * k)) * 4;
                samples[out] = density_value;
                samples[out + 1] = emission_value;
                samples[out + 2] = extra;
            }
        }
    }

    Ok(GpuVolumeBuffer {
        path: path.to_path_buf(),
        density_grid: density.name().to_string(),
        emission_grid: emission.map(|(grid, _)| grid.name().to_string()),
        mode: shading.emission_mode,
        min,
        source_max,
        source_transform: density_transform,
        dims,
        stride,
        density_unit,
        transform: baked_transform,
        sampling_bounds,
        samples,
        nano_bytes: density_handle.size(),
        active_voxels: density_handle.header(0).map_or(0, |h| h.active_voxel_count()),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::engine::scene::volume::{load_frame, VolumeGrid};

    fn fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/vdb/smallCampfire_0000.vdb")
    }

    #[test]
    fn reduced_domain_keeps_source_origin_and_faces() {
        let source = VolumeTransform { translation: [10.0, -20.0, 50.0], voxel_size: [0.5, 2.0, 4.0] };
        let min = [-17, 23, -4];
        let max = [10, 37, 8];
        for stride in [1, 2, 3] {
            let (baked, (lo, hi)) = baked_domain(source, min, max, stride);
            for axis in 0..3 {
                let a = source.translation[axis];
                let v = source.voxel_size[axis];
                let first = a + f64::from(min[axis]) * v;
                assert_eq!(baked.translation[axis], first);
                assert_eq!(baked.translation[axis] + baked.voxel_size[axis] * 2.0, first + 2.0 * v * f64::from(stride));
                for (index, face) in [(lo[axis], f64::from(min[axis]) - 0.5), (hi[axis], f64::from(max[axis]) + 0.5)] {
                    assert!((baked.translation[axis] + f64::from(index) * baked.voxel_size[axis] - (a + face * v)).abs() < 1.0e-4);
                }
            }
        }
    }

    #[test]
    fn stride_keeps_large_grids_bounded() {
        assert_eq!(choose_stride([100, 100, 100], 1_000_000), 1);
        assert_eq!(choose_stride([100, 100, 100], 500_000), 2);
        assert!(choose_stride([4096, 4096, 4096], MAX_GPU_VOXELS) > 1);
    }

    #[test]
    fn rgb_payload_round_trips_through_the_float_bits() {
        let packed = pack_rgb([1.0, 0.5, 0.0]);
        let unpacked = unpack_rgb(packed);
        assert!((unpacked[0] - 1.0).abs() < 0.01);
        assert!((unpacked[1] - 0.5).abs() < 0.01);
        assert!(unpack_rgb(packed)[2] < 0.01);
    }

    #[test]
    fn nanovdb_buffer_matches_the_cpu_reference() {
        let path = fixture();
        let shading = VolumeShading::default();
        let baked = build_from_file(&path, "density", Some("flames"), &shading)
            .expect("NanoVDB bake must succeed on the Embergen fixture");

        assert_eq!(baked.min, [19, 21, 2]);
        assert_eq!(baked.dims, [107, 117, 171]);
        assert_eq!(baked.stride, 1);
        assert_eq!(baked.sample_count(), 107 * 117 * 171);
        assert_eq!(baked.active_voxels, 154_420);
        assert!(baked.nano_bytes >= 3_000_000);
        assert_eq!(baked.mode, EmissionMode::Heat);

        let frame = load_frame(&path, 0).expect("CPU frame loads");
        let density = frame.grid("density").expect("density grid");
        let emission = frame.grid("flames").expect("flames grid");

        for coord in [[48, 64, 40], [70, 90, 80], [100, 120, 140]] {
            let point = [coord[0] as f32, coord[1] as f32, coord[2] as f32];
            let index = (
                (coord[0] - baked.min[0]) as usize
                + baked.dims[0] as usize * (
                    (coord[1] - baked.min[1]) as usize
                    + baked.dims[1] as usize * (coord[2] - baked.min[2]) as usize
                )
            ) * 4;
            let expected_density = VolumeGrid::sampler(density).sample(point);
            let expected_emission = VolumeGrid::sampler(emission).sample(point).max(0.0);
            assert!(
                (baked.samples[index] - expected_density).abs() < 1e-4,
                "density mismatch at {coord:?}: {} vs {}",
                baked.samples[index],
                expected_density
            );
            assert!(
                (baked.samples[index + 1] - expected_emission).abs() < 1e-4,
                "emission mismatch at {coord:?}: {} vs {}",
                baked.samples[index + 1],
                expected_emission
            );
        }
    }
}
