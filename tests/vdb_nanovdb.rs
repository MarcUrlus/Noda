//! Phase 3 spike: convert the real Embergen frame to NanoVDB and check that
//! the pointer-free buffer agrees with the native reader used by the CPU path.

use std::path::PathBuf;
use std::time::Instant;

use vdb::nanovdb::create_nano_grid;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/vdb/smallCampfire_0000.vdb")
}

#[test]
fn nanovdb_converts_the_embergen_density_grid() {
    let path = fixture();
    assert!(path.exists(), "missing VDB fixture: {}", path.display());

    let started = Instant::now();
    let file = vdb::io::File::open(&path).expect("open VDB with OpenVDB-rs");
    let grids = file.read_grids().expect("read grids with OpenVDB-rs");
    let read = started.elapsed();

    let names: Vec<_> = grids.iter().map(|g| g.name().to_string()).collect();
    assert!(names.iter().any(|n| n == "density"), "grids: {names:?}");
    assert!(names.iter().any(|n| n == "flames"), "grids: {names:?}");

    let density = grids
        .iter()
        .find(|g| g.name() == "density")
        .and_then(|g| g.as_float())
        .expect("density must be a float grid");
    assert_eq!(density.active_voxel_count(), 154_420);

    let started = Instant::now();
    let handle = create_nano_grid::<f32, f32>(density);
    let converted = started.elapsed();

    assert!(!handle.is_empty());
    assert_eq!(handle.grid_count(), 1);
    assert_eq!(handle.data().as_ptr() as usize % 32, 0, "NanoVDB buffer must be 32-byte aligned");

    let header = handle.header(0).expect("NanoVDB grid header");
    assert_eq!(header.grid_name(), "density");
    assert_eq!(header.grid_type(), vdb::nanovdb::GridType::Float);
    assert!(header.active_voxel_count() >= 154_420);

    let nano = handle.grid::<f32>(0).expect("typed NanoVDB density grid");
    let accessor = nano.accessor();

    // The CPU path uses this exact coord as its first golden sample.
    let probe = vdb::Coord::new(48, 64, 40);
    let expected = density.get_value(&probe);
    let actual = accessor.get_value(probe);
    assert!(
        (actual - expected).abs() <= expected.abs() * 1e-4 + 1e-6,
        "NanoVDB value {actual} differs from OpenVDB value {expected} at {probe:?}"
    );

    println!(
        "NanoVDB spike: read {read:?}, convert {converted:?}, buffer {} bytes, {} active voxels",
        handle.size(),
        header.active_voxel_count()
    );
}
